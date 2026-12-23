/**
 * Pure classification helpers shared by the trace-mcp OpenCode plugin and its
 * tests. No I/O, no OpenCode API types — these are the routing rules.
 *
 * The rules mirror the Claude Code guard hook (`hooks/trace-mcp-guard.sh`):
 * non-code files and targeted reads are always allowed, `.env` files are
 * always routed through `get_env_vars`, and code exploration is allowed for a
 * short streak before the guard starts steering it to trace-mcp tools.
 */

/** Source extensions the guard protects (mirrors CODE_EXT_RE in the hook). */
export const CODE_EXT_RE =
  /\.(ts|tsx|js|jsx|mjs|cjs|py|pyi|go|rs|java|kt|kts|rb|php|cs|cpp|c|h|hpp|swift|scala|vue|svelte|astro|blade\.php)$/i;

/** Non-code extensions that are always allowed to be read/searched natively. */
export const NONCODE_EXT_RE =
  /\.(md|json|jsonc|yaml|yml|toml|ini|cfg|txt|html|xml|csv|svg|lock|log|sh|bash|zsh|fish|ps1|bat|cmd|dockerfile|dockerignore|gitignore|gitattributes|editorconfig|prettierrc|eslintrc|stylelintrc)$/i;

/** Sensitive env filename pattern (`.env`, `.env.local`). */
export const ENV_FILE_RE = /\.env(\.[a-zA-Z0-9._-]+)?$/i;

/** Committed example/template env files are allowed. */
export const ENV_EXAMPLE_RE =
  /\.env\.(example|examples|sample|samples|template|templates|dist|defaults?|docs?)$/i;

/**
 * True when a glob/include filter mentions `.env` and is not a template file
 * (e.g. `.env*`, `.env.*`, or a path-prefixed `.env` glob). Used by grep
 * include and glob filters, where the value is a pattern rather than a path.
 */
export function mentionsSensitiveEnv(value: string): boolean {
  const v = String(value ?? '');
  if (!/\.env/i.test(v)) return false;
  return !ENV_EXAMPLE_RE.test(v);
}

/** Split a shell command into unquoted tokens across quotes and operators. */
export function splitShellTokens(command: string): string[] {
  const out: string[] = [];
  let cur = '';
  let quote: '"' | "'" | null = null;
  const push = () => {
    if (cur.length > 0) {
      out.push(cur);
      cur = '';
    }
  };
  const text = String(command ?? '');
  for (let i = 0; i < text.length; i++) {
    const ch = text[i];
    if (quote) {
      if (ch === '\\' && quote === '"' && i + 1 < text.length) {
        cur += text[i + 1];
        i++;
      } else if (ch === quote) {
        quote = null;
      } else {
        cur += ch;
      }
      continue;
    }
    if (ch === '"' || ch === "'") {
      quote = ch;
      continue;
    }
    if (ch === '\\' && i + 1 < text.length) {
      cur += text[i + 1];
      i++;
      continue;
    }
    if (/[\s|&;<>()]/.test(ch)) {
      push();
      continue;
    }
    cur += ch;
  }
  push();
  return out;
}

/**
 * True when one shell token names (or globs) a sensitive `.env` file. The
 * template exemption is applied per token, so `diff .env .env.example` still
 * flags the first path while `cat .env.example` stays allowed.
 */
export function isSensitiveEnvToken(token: string): boolean {
  const tok = String(token ?? '').replace(/^['"]|['"]$/g, '');
  if (!tok) return false;
  if (ENV_EXAMPLE_RE.test(tok)) return false;
  const eq = tok.lastIndexOf('=');
  const candidate = eq >= 0 ? tok.slice(eq + 1) : tok;
  if (!candidate) return false;
  // Path prefixes are fine; `process.env.X`-style identifiers are not paths.
  if (/(^|[/\\:=])\.env(\.[a-zA-Z0-9._-]+)?$/i.test(candidate)) return true;
  if (/\.env/i.test(candidate) && /[*?[\]]/.test(candidate)) {
    const stem = candidate.replace(/[*?[\]]+.*$/, '');
    return !ENV_EXAMPLE_RE.test(stem);
  }
  return false;
}

/** Relationship questions skip the navigation-streak gate (guard v2). */
export const RELATIONSHIP_RE =
  /(who (calls|uses|invokes|imports)|call(ers|ed by|[- ]graph)|what (breaks|will break|would break)|blast radius|impact of (changing|renaming|removing)|affected by|safe to (change|rename|delete|remove)|(which|what) tests|tests? (cover|covering|for)|test coverage (for|of)|all (usages|references|callers|dependents)|where is .* used|depends on this|reverse dependenc)/i;

export const RELATIONSHIP_RE_RU =
  /(кто (вызывает|использует|импортирует)|что сломается|что затрон|на что повлия|какие тесты|где используется|кто зависит|все (вызовы|использования|места использования))/i;

/** Extensions checked anywhere inside a shell command (mirrors CODE_EXT_ANYWHERE_RE). */
const CODE_EXT_ANYWHERE_RE =
  /\.(ts|tsx|js|jsx|mjs|cjs|py|pyi|go|rs|java|kt|kts|rb|php|cs|cpp|c|h|hpp|swift|scala|vue|svelte|astro|blade\.php)(?![a-zA-Z0-9])/i;

/** Source-tree directory heuristic used for pathless recursive commands. */
const SOURCE_DIR_RE =
  /(^|[ |;&'"/])(src|lib|app|apps|pkg|packages|server|client|internal|modules|services|pipelines|cmd|tests?|specs?|features?)($|[ |;&'"/])/i;
const EXCLUDE_DIR_RE = /(node_modules|vendor|dist|build|\.git|target|out|coverage)(\/|[ |;&'"]|$)/i;
const SAFE_ROOT_RE = /(^|[ ])(\.|\.\/|\$PWD|\/tmp|\/var\/folders)([ ]|$)/i;

/** Commands that are never treated as code exploration. */
const SAFE_BASH_RE =
  /^((([A-Z_][A-Z0-9_]*=[^ ]*) +)*)(git|npm|npx|pnpm|yarn|bun|node|deno|cargo|go|make|mvn|gradle|docker|kubectl|helm|terraform|pip|poetry|uv|pytest|vitest|jest|phpunit|composer|artisan|rails|bundle|mix|dotnet|cmake|ninja|meson)( |$)/i;

/** Native OpenCode tools that navigate or read source. Lower-case names. */
export const NAVIGATION_TOOLS = new Set([
  'read',
  'read_file',
  'grep',
  'glob',
  'list',
  'ls',
  'bash',
  'shell',
  'task',
  'agent',
]);

/** OpenCode's built-in tools (not MCP tools). Used to recognise trace tools. */
export const BUILTIN_TOOLS = new Set([
  'read',
  'read_file',
  'write',
  'write_file',
  'edit',
  'edit_file',
  'multiedit',
  'patch',
  'apply_patch',
  'bash',
  'shell',
  'glob',
  'grep',
  'list',
  'ls',
  'webfetch',
  'websearch',
  'task',
  'agent',
  'todowrite',
  'todoread',
  'todo_write',
  'todo_read',
  'skill',
  'question',
  'invalid',
]);

/**
 * Trace tools that record a consultation. Kept broad on purpose: a tool name
 * we miss only means the file-marker fallback decides, never a wrong deny.
 */
export const TRACE_TOOL_NAMES = new Set([
  'search',
  'search_text',
  'get_outline',
  'get_symbol',
  'find_usages',
  'get_call_graph',
  'get_change_impact',
  'get_project_map',
  'get_feature_context',
  'get_task_context',
  'get_context_bundle',
  'suggest_queries',
  'get_index_health',
  'load_tools',
  'batch',
  'register_edit',
  'get_diagnostics',
  'remember_decision',
  'query_decisions',
  'invalidate_decision',
  'mine_sessions',
  'get_tests_for',
  'get_implementations',
  'get_related_symbols',
  'get_type_hierarchy',
  'reindex',
  'get_wake_up',
  'get_env_vars',
  'list_projects',
  'call_project_tool',
  'check_duplication',
  'traverse_graph',
  'self_audit',
  'get_dead_code',
  'get_dead_exports',
  'get_complexity_report',
  'get_risk_hotspots',
  'get_tech_debt',
  'get_optimization_report',
  'get_request_flow',
  'get_model_context',
  'get_component_tree',
  'get_circular_imports',
  'get_untested_symbols',
  'get_changed_symbols',
  'compare_branches',
  'trace_state_init',
  'trace_state_patch',
  'trace_state_get',
  'trace_state_add_dead_end',
  'trace_state_checkpoint',
  'trace_state_list',
  'trace_state_rollback',
]);

export function normalizeToolName(name: string): string {
  return String(name ?? '')
    .trim()
    .toLowerCase();
}

export interface TraceToolMatch {
  matched: boolean;
  /** The bare trace tool name (e.g. `get_outline`) when recognised. */
  bare?: string;
}

/**
 * Decide whether `name` is a trace-mcp MCP tool. OpenCode exposes MCP tools
 * with a server prefix (`<server>_<tool>`, `<server>-<tool>`, `<server>:<tool>`
 * or `<server>.<tool>`); we also accept a bare tool name for plugin tests and
 * hosts that strip the prefix.
 */
export function matchTraceTool(
  name: string,
  serverNames: string[] = ['trace-mcp', 'trace'],
): TraceToolMatch {
  const norm = normalizeToolName(name);
  if (!norm) return { matched: false };
  if (TRACE_TOOL_NAMES.has(norm)) return { matched: true, bare: norm };

  const prefixes = new Set<string>();
  for (const s of serverNames) {
    const p = normalizeToolName(s).replace(/[\s]+/g, '_');
    if (p) {
      prefixes.add(`${p}_`);
      prefixes.add(`${p}-`);
      prefixes.add(`${p}:`);
      prefixes.add(`${p}.`);
      prefixes.add(`${p}__`);
      prefixes.add(`mcp__${p}__`);
    }
  }
  for (const prefix of prefixes) {
    if (norm.startsWith(prefix)) {
      const bare = norm.slice(prefix.length);
      if (TRACE_TOOL_NAMES.has(bare)) return { matched: true, bare };
    }
  }
  // Last resort: any non-builtin MCP tool whose server segment mentions trace.
  if (!BUILTIN_TOOLS.has(norm) && serverNames.some((s) => /^trace(?:-?mcp)?$/i.test(s))) {
    const m = /(?:^|[_:.-])trace(?:[-_]?mcp)?[_:.-]([a-z0-9_]+)$/.exec(norm);
    if (m && TRACE_TOOL_NAMES.has(m[1])) return { matched: true, bare: m[1] };
  }
  return { matched: false };
}

export function isSensitiveEnvPath(filePath: string): boolean {
  const p = String(filePath ?? '');
  if (!p) return false;
  if (ENV_EXAMPLE_RE.test(p)) return false;
  return ENV_FILE_RE.test(p);
}

export function isCodePath(filePath: string): boolean {
  const p = String(filePath ?? '');
  if (!p) return false;
  return CODE_EXT_RE.test(p);
}

export function isNonCodePath(filePath: string): boolean {
  const p = String(filePath ?? '');
  if (!p) return false;
  return NONCODE_EXT_RE.test(p);
}

export function looksLikeRelationshipQuestion(prompt: string): boolean {
  const p = String(prompt ?? '');
  return RELATIONSHIP_RE.test(p) || RELATIONSHIP_RE_RU.test(p);
}

/** Strip trailing `/` without a regex (avoids quadratic backtracking). */
function stripTrailingSlashes(value: string): string {
  let out = value;
  while (out.endsWith('/')) out = out.slice(0, -1);
  return out;
}

/** Strip trailing `/` or `\` without a regex (avoids quadratic backtracking). */
function stripTrailingSeparators(value: string): string {
  let out = value;
  while (out.endsWith('/') || out.endsWith('\\')) out = out.slice(0, -1);
  return out;
}

/** Normalise a path relative to a root for display and marker hashing. */
export function toProjectRelative(filePath: string, root: string): string {
  const p = String(filePath ?? '').replace(/\\/g, '/');
  if (p.startsWith('./')) return p.slice(2);
  const r = stripTrailingSlashes(String(root ?? '').replace(/\\/g, '/'));
  if (r && p.startsWith(`${r}/`)) return p.slice(r.length + 1);
  return p;
}

/** Canonical marker key, mirroring src/server/consultation-markers.ts. */
export function canonicalMarkerKey(filePath: string, root: string): string {
  let rel = toProjectRelative(filePath, root);
  while (rel.startsWith('./')) rel = rel.slice(2);
  const base = stripTrailingSeparators(String(root ?? ''))
    .split(/[\\/]/)
    .filter(Boolean)
    .pop();
  if (base && rel.startsWith(`${base}/`)) rel = rel.slice(base.length + 1);
  return rel || toProjectRelative(filePath, root);
}

/** File paths a trace tool call consulted (mirrors extractConsultedFiles). */
export function extractConsultedFiles(toolName: string, args: Record<string, unknown>): string[] {
  const bare = TRACE_TOOL_NAMES.has(normalizeToolName(toolName))
    ? normalizeToolName(toolName)
    : toolName;
  const files: string[] = [];
  const add = (v: unknown) => {
    if (typeof v === 'string' && v.length > 0) files.push(v);
  };
  const addSymbol = (v: unknown) => {
    if (typeof v === 'string' && v.includes('::')) add(v.split('::')[0]);
  };

  switch (bare) {
    case 'get_outline':
    case 'get_complexity_report':
    case 'get_control_flow':
    case 'get_dataflow':
      add(args.path);
      add(args.file_path);
      break;
    case 'get_symbol':
    case 'get_call_graph':
    case 'get_change_impact':
    case 'find_usages':
    case 'get_tests_for':
    case 'get_type_hierarchy':
      add(args.path);
      add(args.file_path);
      addSymbol(args.symbol_id);
      addSymbol(args.fqn);
      break;
    case 'get_context_bundle':
      add(args.path);
      add(args.file_path);
      addSymbol(args.symbol_id);
      if (Array.isArray(args.symbol_ids)) for (const s of args.symbol_ids) addSymbol(s);
      break;
    case 'register_edit':
      add(args.file_path);
      add(args.path);
      break;
    default:
      add(args.path);
      add(args.file_path);
      addSymbol(args.symbol_id);
      addSymbol(args.fqn);
  }
  return [...new Set(files)];
}

export type BashViolation =
  | 'env'
  | 'git-show'
  | 'git-log-p'
  | 'git-diff'
  | 'ls-find'
  | 'grep-cat'
  | 'stdin-redirect'
  | 'ast-grep'
  | null;

export interface BashClassification {
  violation: BashViolation;
  /** Human-readable reason used in guard messages. */
  reason?: string;
  files: string[];
}

/**
 * Classify a shell command. Only code-exploration shapes are flagged; builds,
 * tests, git status and system commands stay allowed.
 */
export function classifyBash(command: string): BashClassification {
  const cmd = String(command ?? '');
  if (!cmd.trim()) return { violation: null, files: [] };

  if (splitShellTokens(cmd).some((tok) => isSensitiveEnvToken(tok))) {
    return { violation: 'env', reason: 'accesses .env files', files: [] };
  }
  if (/(^|[ |;&])git +stash( |$)/.test(cmd)) return { violation: null, files: [] };
  if (/(^|[ |;&])git +show +(--[a-zA-Z=-]+ +)*stash@\{[0-9]+\}(:|$| )/.test(cmd)) {
    return { violation: null, files: [] };
  }
  if (/(^|[ |;&])git +(show|blame|cat-file)( |$)/.test(cmd) && CODE_EXT_ANYWHERE_RE.test(cmd)) {
    return {
      violation: 'git-show',
      reason: 'reads code files via git show/blame/cat-file',
      files: extractPathsFromCommand(cmd),
    };
  }
  if (/(^|[ |;&])git +log +.*(-p|--patch)( |$)/.test(cmd) && CODE_EXT_ANYWHERE_RE.test(cmd)) {
    return {
      violation: 'git-log-p',
      reason: 'reads code diffs via git log -p',
      files: extractPathsFromCommand(cmd),
    };
  }
  if (/(^|[ |;&])git +diff( |$)/.test(cmd) && CODE_EXT_ANYWHERE_RE.test(cmd)) {
    return {
      violation: 'git-diff',
      reason: 'reads code diffs via git diff',
      files: extractPathsFromCommand(cmd),
    };
  }
  if (
    /(^|[ |;&]|xargs +)(ls|find)( |$)/.test(cmd) &&
    SOURCE_DIR_RE.test(cmd) &&
    !EXCLUDE_DIR_RE.test(cmd) &&
    !SAFE_ROOT_RE.test(cmd)
  ) {
    return { violation: 'ls-find', reason: 'lists source directories via ls/find', files: [] };
  }
  if (SAFE_BASH_RE.test(cmd)) return { violation: null, files: [] };
  if (
    /(^|[ |;&]|xargs +)(grep|rg|find|cat|head|tail|less|more|awk|sed|bat|view|subl|code)( |$)/.test(
      cmd,
    ) &&
    !EXCLUDE_DIR_RE.test(cmd) &&
    !SAFE_ROOT_RE.test(cmd) &&
    (CODE_EXT_ANYWHERE_RE.test(cmd) || SOURCE_DIR_RE.test(cmd))
  ) {
    return {
      violation: 'grep-cat',
      reason: 'searches or prints source files via shell',
      files: extractPathsFromCommand(cmd),
    };
  }
  if (/< +[^ ]+/.test(cmd) && CODE_EXT_ANYWHERE_RE.test(cmd)) {
    return { violation: 'stdin-redirect', reason: 'reads source via shell redirect', files: [] };
  }
  if (/(^|[ |;&])(ast-grep|sg|semgrep)( |$)/.test(cmd) && !EXCLUDE_DIR_RE.test(cmd)) {
    return { violation: 'ast-grep', reason: 'runs a code search CLI over source', files: [] };
  }
  return { violation: null, files: [] };
}

/** Best-effort extraction of path-looking tokens from a shell command. */
export function extractPathsFromCommand(command: string): string[] {
  const out: string[] = [];
  const tokens = String(command ?? '').split(/\s+/);
  for (const raw of tokens) {
    const tok = raw.replace(/^['"]|['"]$/g, '').replace(/[;,)]+$/, '');
    if (!tok) continue;
    if (
      /(^|\/)[\w.@-]+\.(ts|tsx|js|jsx|mjs|cjs|py|pyi|go|rs|java|kt|kts|rb|php|cs|cpp|c|h|hpp|swift|scala|vue|svelte|astro)$/i.test(
        tok,
      )
    ) {
      out.push(tok);
    }
  }
  return [...new Set(out)];
}

/** First user text in a `chat.message` parts array (for prompt analysis). */
export function extractPromptText(parts: unknown): string {
  if (typeof parts === 'string') return parts;
  if (!Array.isArray(parts)) return '';
  const chunks: string[] = [];
  for (const part of parts) {
    if (!part || typeof part !== 'object') continue;
    const p = part as Record<string, unknown>;
    if (p.type === 'text' && typeof p.text === 'string') chunks.push(p.text);
  }
  return chunks.join('\n');
}
