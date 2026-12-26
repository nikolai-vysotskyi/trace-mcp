/**
 * Pure classification helpers shared by the trace-mcp OpenCode plugin and its
 * tests. No I/O, no OpenCode API types — these are the routing rules.
 *
 * The rules mirror the Claude Code guard hook (`hooks/trace-mcp-guard.sh`):
 * non-code files and targeted reads are always allowed, `.env` files are
 * always routed through `get_env_vars`, and code exploration/mutation is
 * steered to trace-mcp tools (hard-routed by default; `navigationMin` can
 * restore a streak).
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
  /(^|[ |;&'"/])(src|lib|app|apps|pkg|packages|server|client|internal|modules|services|pipelines|cmd|tests?|specs?|features?|routes|config|database|resources|templates|migrations|bootstrap|public|traits|entities|domain|infra)($|[ |;&'"/])/i;
const EXCLUDE_DIR_RE = /(node_modules|vendor|dist|build|\.git|target|out|coverage)(\/|[ |;&'"]|$)/i;
const SAFE_ROOT_RE = /(^|[ ])(\.|\.\/|\$PWD|\/tmp|\/var\/folders)([ ]|$)/i;

/** Commands that are never treated as code exploration. */
const SAFE_BASH_RE =
  /^((([A-Z_][A-Z0-9_]*=[^ ]*) +)*)(git|npm|npx|pnpm|yarn|bun|node|deno|cargo|go|make|mvn|gradle|docker|kubectl|helm|terraform|pip|poetry|uv|pytest|vitest|jest|phpunit|composer|artisan|rails|bundle|mix|dotnet|cmake|ninja|meson)( |$)/i;

/** Split a shell command into top-level segments, respecting quotes/escapes. */
function splitShellSegments(command: string): string[] {
  const segments: string[] = [];
  let current = '';
  let quote: '"' | "'" | null = null;
  for (let i = 0; i < command.length; i++) {
    const ch = command[i];
    if (quote) {
      current += ch;
      if (quote === '"' && ch === '\\' && i + 1 < command.length) {
        current += command[++i];
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '\\' && i + 1 < command.length) {
      current += ch + command[++i];
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      current += ch;
      continue;
    }
    // `>&` / `&>` are redirections, not command separators.
    const redirectAmp = ch === '&' && (command[i - 1] === '>' || command[i + 1] === '>');
    if (!redirectAmp && (ch === '\n' || ch === ';' || ch === '&' || ch === '|')) {
      if (current.trim()) segments.push(current.trim());
      current = '';
      if ((ch === '&' || ch === '|') && command[i + 1] === ch) i++;
      continue;
    }
    current += ch;
  }
  if (current.trim()) segments.push(current.trim());
  return segments;
}

/** True only when every top-level command segment is a safe build/test runner. */
function isSafeBashCommand(command: string): boolean {
  const segments = splitShellSegments(command);
  return segments.length > 0 && segments.every((segment) => SAFE_BASH_RE.test(segment));
}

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
  'execute',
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
  'verify_patch',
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

/** Web source files that count as code changes (even though reads may be allowed). */
const WEB_SOURCE_EXT_RE = /\.(html?|css|scss|sass|less)$/i;

/** True when a write/edit target is source or web code (gated for one-shot edits). */
export function isCodeWritePath(filePath: string): boolean {
  const p = String(filePath ?? '');
  if (!p) return false;
  return CODE_EXT_RE.test(p) || WEB_SOURCE_EXT_RE.test(p);
}

const READ_CMD_RE = /(^|[;&|(\n]\s*)(find|tree|cat|head|tail|less|more|grep|rg|sed|awk|bat)\b/i;
const LS_DIR_RE = /(^|[;&|(\n]\s*)ls\b/i;
const GIT_READ_RE = /(^|[;&|(\n]\s*)git\s+(show|blame|diff|grep)\b/i;
const GIT_LOG_PATCH_RE = /(^|[;&|(\n]\s*)git\s+log\b[^;&|\n]*\s(?:-p|--patch)\b/i;
const GIT_FILES_RE = /(^|[;&|(\n]\s*)git\s+ls-files\b/i;

/** Read-only output filters that only consume a previous pipeline stage. */
const PIPE_FILTER_CMD_RE =
  /^(?:head|tail|grep|rg|wc|sort|uniq|less|more|cat|sed|awk|cut|tr|column|nl|bat)\b/i;

interface ShellPiece {
  sep: string;
  text: string;
}

/** Split a shell command at top-level operators, keeping each separator. */
function splitShellPieces(command: string): ShellPiece[] {
  const pieces: ShellPiece[] = [];
  let cur = '';
  let sep = '';
  let quote: '"' | "'" | null = null;
  const push = () => {
    if (cur.trim()) {
      pieces.push({ sep, text: cur.trim() });
      sep = '';
    }
    cur = '';
  };
  for (let i = 0; i < command.length; i++) {
    const ch = command[i];
    if (quote) {
      cur += ch;
      if (ch === '\\' && quote === '"' && i + 1 < command.length) {
        cur += command[++i];
        continue;
      }
      if (ch === quote) quote = null;
      continue;
    }
    if (ch === '\\' && i + 1 < command.length) {
      cur += ch + command[++i];
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      cur += ch;
      continue;
    }
    const redirectAmp = ch === '&' && (command[i - 1] === '>' || command[i + 1] === '>');
    if (!redirectAmp && (ch === '\n' || ch === ';' || ch === '&' || ch === '|')) {
      push();
      let op = ch;
      if ((ch === '&' || ch === '|') && command[i + 1] === ch) op += command[++i];
      sep = op;
      continue;
    }
    cur += ch;
  }
  push();
  return pieces;
}

/**
 * Drop output-filter stages piped from a safe build/test runner, e.g.
 * `npx vitest run src/app.test.ts 2>&1 | tail -30`. Source reads that are not
 * downstream of a runner (`cat src/app.ts | head`) are left untouched.
 */
export function stripRunnerOutputPipes(command: string): string {
  const text = String(command ?? '');
  if (!text.includes('|')) return text;
  const pieces = splitShellPieces(text);
  const kept: ShellPiece[] = [];
  let chainSafe = false;
  for (const piece of pieces) {
    const isPipe = piece.sep === '|';
    if (!isPipe) chainSafe = SAFE_BASH_RE.test(piece.text);
    else if (chainSafe && PIPE_FILTER_CMD_RE.test(piece.text)) continue;
    kept.push(piece);
  }
  if (kept.length === pieces.length) return text;
  let out = '';
  for (const piece of kept) {
    if (!out) out = piece.text;
    else out += piece.sep ? ` ${piece.sep} ${piece.text}` : ` ${piece.text}`;
  }
  return out;
}

/**
 * Shell command that reads or searches source code and should wait for the
 * first trace consultation. Non-code reads (README, package.json), benign
 * commands (`git status`, `ls -la` at the repo root) and output filters piped
 * from safe build/test runners stay allowed.
 */
export function isExploratoryShell(command: string, root?: string): boolean {
  const cmd = stripRunnerOutputPipes(stripHeredocBodies(String(command ?? '')));
  if (!cmd.trim()) return false;
  if (EXCLUDE_DIR_RE.test(stripRootPrefix(cmd, root))) return false;
  if (GIT_FILES_RE.test(cmd) || GIT_LOG_PATCH_RE.test(cmd)) return true;
  if (LS_DIR_RE.test(cmd) && SOURCE_DIR_RE.test(cmd) && !CODE_EXT_ANYWHERE_RE.test(cmd)) {
    return true;
  }
  if (!READ_CMD_RE.test(cmd) && !GIT_READ_RE.test(cmd)) return false;
  if (!CODE_EXT_ANYWHERE_RE.test(cmd) && !SOURCE_DIR_RE.test(cmd)) return false;
  if (SAFE_ROOT_RE.test(cmd) && !CODE_EXT_ANYWHERE_RE.test(cmd)) return false;
  return true;
}

export function looksLikeRelationshipQuestion(prompt: string): boolean {
  const p = String(prompt ?? '');
  return RELATIONSHIP_RE.test(p) || RELATIONSHIP_RE_RU.test(p);
}

/** Explicit "don't touch the code" instruction (comprehension intent). */
const NO_CHANGE_RE =
  /(ничего не мен[яи]|не мен[яи] (код|файл|файлы|проект)|без изменений (в )?код|only (explain|answer)|do not (change|modify|edit|touch)|don'?t (change|modify|edit|touch)|no (code )?changes)/i;

/** Edit verbs (EN): imperative context below decides whether they apply. */
const EN_EDIT_VERB_SOURCE =
  '(?<![a-zA-Z])(?:add|fix|update|implement|create|modify|change|refactor|rename|remove|delete|patch|introduce|wire|extend|clamp|replace|make|set|ensure|move|return|allow|enable|disable|extract|handle|drop|register)(?![a-zA-Z])';

/**
 * Text that must precede an English edit verb: command start, sentence
 * boundary, bullet/numbered item, `Target: verb ...` spec, or a politeness /
 * request marker. Bare nouns in questions ("the patch verification") fail.
 */
const IMPERATIVE_CUE_RE =
  /(?:^\s*|[.!?;]\s*|\n\s*|(?:^|\n)[ \t]*(?:[-*+]|\d+[.)])[ \t]+(?:(?:also|then|now|just)\b[,\s]+)?|(?:^|[.!?;]|\n)\s*(?:also|then|now|just)\b[,\s]+|(?:^|\n)\s*[\w$-]+(?:(?:::|[\\/.])[\w$-]+)*:\s+|\b(?:please|pls|kindly|let'?s|can you|could you|would you|will you|you should|we should|i need you to|i want you to|i'?d like you to|need to|needs to|want to|wants to|have to|has to|forget to|remember to|be sure to)(?:[,\s]+(?:also|then|now|just))?[,\s]+)$/i;

/** Russian imperative edit verbs only (no nouns or how-to infinitives). */
const EDIT_VERB_RE_RU =
  /(?<![а-яёА-ЯЁ])(?:добавь|добавьте|поправь|поправьте|исправь|исправьте|расширь|расширьте|обнови|обновите|создай|создайте|реализуй|реализуйте|удали|удалите|переименуй|переименуйте|измени|измените|поменяй|поменяйте|замени|замените|внедри|внедрите|настрой|настройте|почини|почините|допиши|допишите|впиши|впишите|убери|уберите|сделай|сделайте|переделай|переделайте|вынеси|вынесите)(?![а-яёА-ЯЁ])/i;

function hasEnglishEditVerb(prompt: string): boolean {
  for (const m of prompt.matchAll(new RegExp(EN_EDIT_VERB_SOURCE, 'gi'))) {
    const index = m.index ?? 0;
    const before = prompt.slice(0, index);
    const after = prompt.slice(index + m[0].length);
    // Require an explicit object/continuation after the verb (not `create()`).
    if (!/^[ \t]+\S/.test(after)) continue;
    if (IMPERATIVE_CUE_RE.test(before)) return true;
  }
  return false;
}

/**
 * True when the user prompt asks for an edit (add/fix/update/...). A prompt
 * that explicitly says "don't change anything" wins, so a comprehension
 * question that happens to mention "change" stays a question. English verbs
 * are letter-bounded and require imperative context; Russian matches only
 * imperative forms, so nouns and how-to questions ("address", "prefix",
 * "fixture", "the patch verification", "настройки", "как создать") stay
 * comprehension.
 */
export function looksLikeEditTask(prompt: string): boolean {
  const p = String(prompt ?? '');
  if (NO_CHANGE_RE.test(p)) return false;
  return hasEnglishEditVerb(p) || EDIT_VERB_RE_RU.test(p);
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

/** Resolve a (possibly server-prefixed) trace tool name to its bare name. */
export function bareTraceToolName(name: string): string {
  const norm = normalizeToolName(name);
  if (TRACE_TOOL_NAMES.has(norm)) return norm;
  const match = matchTraceTool(String(name ?? ''));
  if (match.matched && match.bare) return match.bare;
  return norm;
}

/** File paths a trace tool call consulted (mirrors extractConsultedFiles). */
export function extractConsultedFiles(
  toolName: string,
  args: Record<string, unknown>,
  depth = 0,
): string[] {
  const bare = bareTraceToolName(toolName);
  const safeArgs = args && typeof args === 'object' ? args : {};
  const files: string[] = [];

  // `batch` wraps independent tool calls in `calls[]`; recurse so get_outline /
  // get_symbol inside a batch still record consultation markers.
  if (bare === 'batch' && depth < 5) {
    const calls = safeArgs.calls;
    if (Array.isArray(calls)) {
      for (const entry of calls) {
        if (!entry || typeof entry !== 'object') continue;
        const call = entry as Record<string, unknown>;
        const nestedTool =
          typeof call.tool === 'string'
            ? call.tool
            : typeof call.name === 'string'
              ? call.name
              : '';
        if (!nestedTool) continue;
        const nestedArgs =
          call.args && typeof call.args === 'object' && !Array.isArray(call.args)
            ? (call.args as Record<string, unknown>)
            : {};
        files.push(...extractConsultedFiles(nestedTool, nestedArgs, depth + 1));
      }
    }
  }

  const add = (v: unknown) => {
    if (typeof v === 'string' && v.length > 0) files.push(v);
  };
  const addSymbol = (v: unknown) => {
    if (typeof v === 'string' && v.includes('::')) files.push(v.split('::')[0]);
  };

  switch (bare) {
    case 'get_outline':
    case 'get_complexity_report':
    case 'get_control_flow':
    case 'get_dataflow':
      add(safeArgs.path);
      add(safeArgs.file_path);
      break;
    case 'get_symbol':
    case 'get_call_graph':
    case 'get_change_impact':
    case 'find_usages':
    case 'get_tests_for':
    case 'get_type_hierarchy':
      add(safeArgs.path);
      add(safeArgs.file_path);
      addSymbol(safeArgs.symbol_id);
      addSymbol(safeArgs.fqn);
      break;
    case 'get_context_bundle':
      add(safeArgs.path);
      add(safeArgs.file_path);
      addSymbol(safeArgs.symbol_id);
      if (Array.isArray(safeArgs.symbol_ids)) for (const s of safeArgs.symbol_ids) addSymbol(s);
      break;
    case 'register_edit':
      add(safeArgs.file_path);
      add(safeArgs.path);
      break;
    case 'get_task_context': {
      // Pack mode may pass an explicit `files` allowlist; task-free context
      // still accepts path/file paths like any other tool.
      const files = safeArgs.files;
      if (Array.isArray(files)) for (const f of files) add(f);
      add(safeArgs.path);
      add(safeArgs.file_path);
      break;
    }
    case 'verify_patch': {
      // Patch files and edit targets are consulted/covered by the call.
      const patch = safeArgs.patch;
      if (patch && typeof patch === 'object' && !Array.isArray(patch)) {
        const p = patch as Record<string, unknown>;
        const written = p.files;
        if (written && typeof written === 'object' && !Array.isArray(written)) {
          for (const f of Object.keys(written as Record<string, unknown>)) add(f);
        }
        if (Array.isArray(p.edits)) {
          for (const e of p.edits) {
            if (e && typeof e === 'object') add((e as Record<string, unknown>).file);
          }
        }
      }
      break;
    }
    default:
      add(safeArgs.path);
      add(safeArgs.file_path);
      addSymbol(safeArgs.symbol_id);
      addSymbol(safeArgs.fqn);
  }
  return [...new Set(files)];
}

export interface CodeModeToolCall {
  tool: string;
  args: Record<string, unknown>;
}

const MISSING_LITERAL = Symbol('missing-literal');
const QUOTE_CLASS = '[\'"\\x60]';

function escapeRegex(value: string): string {
  return value.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

function isIdentifier(value: string): boolean {
  return /^[A-Za-z_$][\w$]*$/.test(value);
}

interface LiteralParser {
  text: string;
  i: number;
}

function skipLiteralSpace(p: LiteralParser): void {
  for (;;) {
    while (p.i < p.text.length && /\s/.test(p.text[p.i])) p.i++;
    if (p.text[p.i] === '/' && p.text[p.i + 1] === '/') {
      p.i += 2;
      while (p.i < p.text.length && p.text[p.i] !== '\n') p.i++;
      continue;
    }
    if (p.text[p.i] === '/' && p.text[p.i + 1] === '*') {
      p.i += 2;
      const end = p.text.indexOf('*/', p.i);
      p.i = end === -1 ? p.text.length : end + 2;
      continue;
    }
    break;
  }
}

function parseQuotedString(p: LiteralParser): string | typeof MISSING_LITERAL {
  const quote = p.text[p.i];
  if (quote !== '"' && quote !== "'" && quote !== '`') return MISSING_LITERAL;
  p.i++;
  let out = '';
  while (p.i < p.text.length) {
    const ch = p.text[p.i++];
    if (ch === quote) return out;
    if (ch !== '\\') {
      if (quote === '`' && ch === '$' && p.text[p.i] === '{') return MISSING_LITERAL;
      out += ch;
      continue;
    }
    if (p.i >= p.text.length) break;
    const esc = p.text[p.i++];
    if (esc === 'n') out += '\n';
    else if (esc === 't') out += '\t';
    else if (esc === 'r') out += '\r';
    else if (esc === 'u' && /^[0-9a-fA-F]{4}$/.test(p.text.slice(p.i, p.i + 4))) {
      out += String.fromCharCode(parseInt(p.text.slice(p.i, p.i + 4), 16));
      p.i += 4;
    } else out += esc;
  }
  return MISSING_LITERAL;
}

/** Skip an arbitrary JS expression until a top-level stop character. */
function skipLiteralExpression(p: LiteralParser, stops: string): void {
  let depth = 0;
  while (p.i < p.text.length) {
    const ch = p.text[p.i];
    if (ch === '"' || ch === "'" || ch === '`') {
      const start = p.i;
      parseQuotedString(p);
      if (p.i === start) p.i++;
      continue;
    }
    if (ch === '/' && p.text[p.i + 1] === '/') {
      p.i += 2;
      while (p.i < p.text.length && p.text[p.i] !== '\n') p.i++;
      continue;
    }
    if (ch === '/' && p.text[p.i + 1] === '*') {
      p.i += 2;
      const end = p.text.indexOf('*/', p.i);
      p.i = end === -1 ? p.text.length : end + 2;
      continue;
    }
    if (depth === 0 && (stops.includes(ch) || ch === ')' || ch === ']' || ch === '}')) return;
    if (ch === '(' || ch === '[' || ch === '{') depth++;
    else if (ch === ')' || ch === ']' || ch === '}') depth--;
    p.i++;
  }
}

/** Skip an expression, guaranteeing progress for unmatched closers. */
function skipLiteralExpressionProgress(p: LiteralParser, stops: string): void {
  const before = p.i;
  skipLiteralExpression(p, stops);
  if (p.i === before && !stops.includes(p.text[p.i] ?? '')) p.i++;
}

function parseLiteralValue(p: LiteralParser): unknown {
  skipLiteralSpace(p);
  const ch = p.text[p.i];
  if (ch === undefined) return MISSING_LITERAL;
  if (ch === '{') return parseLiteralObject(p);
  if (ch === '[') return parseLiteralArray(p);
  if (ch === '"' || ch === "'" || ch === '`') return parseQuotedString(p);
  const num = /^-?\d+(?:\.\d+)?(?:[eE][+-]?\d+)?/.exec(p.text.slice(p.i));
  if (num) {
    p.i += num[0].length;
    return Number(num[0]);
  }
  const id = /^[A-Za-z_$][\w$]*/.exec(p.text.slice(p.i));
  if (id) {
    const word = id[0];
    p.i += word.length;
    if (word === 'true') return true;
    if (word === 'false') return false;
    if (word === 'null') return null;
    return MISSING_LITERAL;
  }
  return MISSING_LITERAL;
}

function parseLiteralObject(p: LiteralParser): Record<string, unknown> | typeof MISSING_LITERAL {
  if (p.text[p.i] !== '{') return MISSING_LITERAL;
  p.i++;
  const obj: Record<string, unknown> = {};
  while (p.i < p.text.length) {
    skipLiteralSpace(p);
    const ch = p.text[p.i];
    if (ch === '}') {
      p.i++;
      return obj;
    }
    if (ch === ',') {
      p.i++;
      continue;
    }
    if (ch === '.' && p.text[p.i + 1] === '.' && p.text[p.i + 2] === '.') {
      p.i += 3;
      skipLiteralExpressionProgress(p, ',}');
      continue;
    }
    let key: string | typeof MISSING_LITERAL = MISSING_LITERAL;
    if (ch === '"' || ch === "'" || ch === '`') key = parseQuotedString(p);
    else {
      const idKey = /^[A-Za-z_$][\w$]*/.exec(p.text.slice(p.i));
      const numKey = /^\d+(?:\.\d+)?/.exec(p.text.slice(p.i));
      if (idKey) {
        key = idKey[0];
        p.i += idKey[0].length;
      } else if (numKey) {
        key = numKey[0];
        p.i += numKey[0].length;
      }
    }
    if (key === MISSING_LITERAL) {
      skipLiteralExpressionProgress(p, ',}');
      continue;
    }
    skipLiteralSpace(p);
    if (p.text[p.i] !== ':') {
      // Shorthand or method property: keep scanning, value is unresolved.
      if (p.text[p.i] !== ',' && p.text[p.i] !== '}') skipLiteralExpressionProgress(p, ',}');
      continue;
    }
    p.i++;
    const value = parseLiteralValue(p);
    if (value !== MISSING_LITERAL) obj[key] = value;
    else skipLiteralExpressionProgress(p, ',}');
    skipLiteralSpace(p);
    if (p.text[p.i] === ',') {
      p.i++;
      continue;
    }
    if (p.text[p.i] === '}') {
      p.i++;
      return obj;
    }
    skipLiteralExpressionProgress(p, ',}');
  }
  return obj;
}

function parseLiteralArray(p: LiteralParser): unknown[] | typeof MISSING_LITERAL {
  if (p.text[p.i] !== '[') return MISSING_LITERAL;
  p.i++;
  const arr: unknown[] = [];
  while (p.i < p.text.length) {
    skipLiteralSpace(p);
    const ch = p.text[p.i];
    if (ch === ']') {
      p.i++;
      return arr;
    }
    if (ch === ',') {
      p.i++;
      continue;
    }
    if (ch === '.' && p.text[p.i + 1] === '.' && p.text[p.i + 2] === '.') {
      p.i += 3;
      skipLiteralExpression(p, ',]');
      continue;
    }
    const start = p.i;
    const value = parseLiteralValue(p);
    if (value !== MISSING_LITERAL) arr.push(value);
    if (p.i === start || value === MISSING_LITERAL) {
      if (p.i === 0 || p.i <= start) p.i++;
      skipLiteralExpression(p, ',]');
    }
    skipLiteralSpace(p);
    if (p.text[p.i] === ',') {
      p.i++;
      continue;
    }
    if (p.text[p.i] === ']') {
      p.i++;
      return arr;
    }
    skipLiteralExpression(p, ',]');
  }
  return arr;
}

function skipQuotedRaw(text: string, start: number): number {
  const quote = text[start];
  let i = start + 1;
  while (i < text.length) {
    const ch = text[i++];
    if (ch === '\\') {
      i++;
      continue;
    }
    if (ch === quote) return i;
  }
  return i;
}

function findCallArguments(code: string, start: number): { text: string; end: number } | null {
  const stack: string[] = ['('];
  const closes: Record<string, string> = { '(': ')', '[': ']', '{': '}' };
  let i = start;
  while (i < code.length) {
    const ch = code[i];
    if (ch === '"' || ch === "'" || ch === '`') {
      i = skipQuotedRaw(code, i);
      continue;
    }
    if (ch === '/' && code[i + 1] === '/') {
      i += 2;
      while (i < code.length && code[i] !== '\n') i++;
      continue;
    }
    if (ch === '/' && code[i + 1] === '*') {
      i += 2;
      const end = code.indexOf('*/', i);
      i = end === -1 ? code.length : end + 2;
      continue;
    }
    if (ch === '(' || ch === '[' || ch === '{') {
      stack.push(ch);
      i++;
      continue;
    }
    if (ch === ')' || ch === ']' || ch === '}') {
      const open = stack[stack.length - 1];
      if (closes[open] === ch) {
        stack.pop();
        if (stack.length === 0) return { text: code.slice(start, i), end: i + 1 };
      }
      i++;
      continue;
    }
    i++;
  }
  return null;
}

/**
 * Extract trace-mcp tool calls written inside OpenCode Code Mode `execute`
 * JavaScript: `tools["trace"].get_outline({ path: ... })`, `tools.trace.*`,
 * and destructured aliases (`const { trace } = tools; trace.search(...)`).
 * Arguments are parsed only from object literals; callers fall back to the
 * per-tool hook events for runtime values.
 */
export function extractCodeModeTraceCalls(
  code: string,
  serverNames: string[] = ['trace-mcp', 'trace'],
): CodeModeToolCall[] {
  const src = String(code ?? '');
  if (!src || src.length > 200_000) return [];
  try {
    const keys = new Set<string>();
    for (const name of serverNames) {
      const raw = String(name ?? '').trim();
      if (!raw) continue;
      keys.add(raw);
      keys.add(raw.replace(/-/g, '_'));
      keys.add(raw.replace(/-/g, ''));
    }
    if (keys.size === 0) return [];

    const idKeys = [...keys].filter(isIdentifier).map(escapeRegex).join('|');
    const allKeys = [...keys].map(escapeRegex).join('|');
    const aliases = new Set<string>();

    // const t = tools["trace"] / tools.trace
    const assignRe = new RegExp(
      `(?:const|let|var)\\s+([A-Za-z_$][\\w$]*)\\s*=\\s*(?:await\\s+)?tools\\s*(?:\\.\\s*(?:${idKeys})(?![\\w$])|\\[\\s*${QUOTE_CLASS}(?:${allKeys})${QUOTE_CLASS}\\s*\\])`,
      'g',
    );
    for (const m of src.matchAll(assignRe)) aliases.add(m[1]);

    // const { trace, "trace-mcp": tm } = tools
    const destructRe = new RegExp(
      `(?:const|let|var)\\s*\\{([^{}]*)\\}\\s*=\\s*(?:await\\s+)?(?<![\\w$])tools\\b`,
      'g',
    );
    for (const m of src.matchAll(destructRe)) {
      for (const part of m[1].split(',')) {
        const trimmed = part.trim();
        if (!trimmed) continue;
        const em = /^(?:(["'`])([^"'`]+)\1|([A-Za-z_$][\w$]*))(?:\s*:\s*([A-Za-z_$][\w$]*))?$/.exec(
          trimmed,
        );
        if (!em) continue;
        const key = em[2] ?? em[3] ?? '';
        if (!keys.has(key)) continue;
        const local = em[4] || (isIdentifier(key) ? key : '');
        if (local && isIdentifier(local)) aliases.add(local);
      }
    }

    const nsParts: string[] = [];
    if (idKeys) nsParts.push(`(?<![\\w$])tools\\s*\\.\\s*(?:${idKeys})(?![\\w$])`);
    nsParts.push(`(?<![\\w$])tools\\s*\\[\\s*${QUOTE_CLASS}(?:${allKeys})${QUOTE_CLASS}\\s*\\]`);
    if (aliases.size > 0) {
      const aliasAlt = [...aliases].map(escapeRegex).join('|');
      nsParts.push(`(?<![\\w$])(?:${aliasAlt})(?![\\w$])`);
    }
    const callRe = new RegExp(
      `(?:${nsParts.join('|')})\\s*(?:(?:\\?\\.|\\.)\\s*([A-Za-z_$][\\w$]*)|\\[\\s*${QUOTE_CLASS}([^"'\\x60]+)${QUOTE_CLASS}\\s*\\])\\s*\\(`,
      'g',
    );

    const calls: CodeModeToolCall[] = [];
    for (const match of src.matchAll(callRe)) {
      const rawMethod = match[1] ?? match[2] ?? '';
      const norm = normalizeToolName(rawMethod);
      const resolved = TRACE_TOOL_NAMES.has(norm)
        ? norm
        : matchTraceTool(rawMethod, serverNames).bare;
      if (!resolved) continue;

      let args: Record<string, unknown> = {};
      const openAt = (match.index ?? 0) + match[0].length;
      const scanned = findCallArguments(src, openAt);
      if (scanned) {
        const p: LiteralParser = { text: scanned.text, i: 0 };
        skipLiteralSpace(p);
        if (p.text[p.i] === '{') {
          const parsed = parseLiteralObject(p);
          if (parsed !== MISSING_LITERAL && parsed && !Array.isArray(parsed)) {
            args = parsed as Record<string, unknown>;
          }
        }
      }
      calls.push({ tool: resolved, args });
    }
    return calls;
  } catch {
    return [];
  }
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
  | 'shell-write'
  | null;

export interface BashClassification {
  violation: BashViolation;
  /** Human-readable reason used in guard messages. */
  reason?: string;
  files: string[];
}

interface HeredocOpener {
  delimiter: string;
  stripTabs: boolean;
}

interface HeredocScanState {
  quote: '"' | "'" | null;
  arithDepth: number;
}

/** Parse a heredoc delimiter starting at the `<<` operator. */
function parseHeredocDelimiter(
  line: string,
  start: number,
): { opener: HeredocOpener; next: number } | null {
  let i = start + 2;
  let stripTabs = false;
  if (line[i] === '-') {
    stripTabs = true;
    i++;
  }
  while (i < line.length && (line[i] === ' ' || line[i] === '\t')) i++;
  if (i >= line.length) return null;
  let delimiter = '';
  if (line[i] === "'" || line[i] === '"') {
    const q = line[i++];
    while (i < line.length && line[i] !== q) {
      if (q === '"' && line[i] === '\\' && i + 1 < line.length) {
        delimiter += line[i + 1];
        i += 2;
        continue;
      }
      delimiter += line[i++];
    }
    if (i >= line.length || line[i] !== q) return null;
    i++;
  } else {
    if (line[i] === '\\' && i + 1 < line.length) i++;
    const m = /^[A-Za-z_][\w.-]*/.exec(line.slice(i));
    if (!m) return null;
    delimiter = m[0];
    i += m[0].length;
  }
  if (!delimiter) return null;
  return { opener: { delimiter, stripTabs }, next: i };
}

/**
 * Find real heredoc operators on one command line. Skips quoted spans,
 * comments, and arithmetic shifts (`$((1 << bits))`, `((x << 1))`), carrying
 * quote/arithmetic state across lines for multi-line quoted arguments.
 */
function scanHeredocOpeners(line: string, state: HeredocScanState): HeredocOpener[] {
  const openers: HeredocOpener[] = [];
  let i = 0;
  while (i < line.length) {
    const ch = line[i];
    if (state.quote) {
      if (state.quote === '"' && ch === '\\' && i + 1 < line.length) {
        i += 2;
        continue;
      }
      if (ch === state.quote) state.quote = null;
      i++;
      continue;
    }
    if (state.arithDepth > 0) {
      if (ch === '\\' && i + 1 < line.length) {
        i += 2;
        continue;
      }
      if (ch === '"' || ch === "'") {
        const q = ch;
        i++;
        while (i < line.length && line[i] !== q) {
          if (q === '"' && line[i] === '\\' && i + 1 < line.length) {
            i += 2;
            continue;
          }
          i++;
        }
        if (i < line.length) i++;
        continue;
      }
      if (ch === '(') state.arithDepth++;
      else if (ch === ')') state.arithDepth = Math.max(0, state.arithDepth - 1);
      i++;
      continue;
    }
    // A `#` at the start of a word begins a comment; the rest of the line is ignored.
    if (ch === '#' && (i === 0 || /[\s;&|()<>]/.test(line[i - 1]))) break;
    if (ch === '\\' && i + 1 < line.length) {
      i += 2;
      continue;
    }
    if (ch === "'" || ch === '"') {
      state.quote = ch;
      i++;
      continue;
    }
    if (line.startsWith('$((', i)) {
      state.arithDepth = 2;
      i += 3;
      continue;
    }
    if (ch === '(' && line[i + 1] === '(') {
      state.arithDepth = 2;
      i += 2;
      continue;
    }
    if (line.startsWith('<<<', i)) {
      i += 3;
      continue;
    }
    if (line.startsWith('<<', i)) {
      const parsed = parseHeredocDelimiter(line, i);
      if (parsed) {
        openers.push(parsed.opener);
        i = parsed.next;
        continue;
      }
      i += 2;
      continue;
    }
    i++;
  }
  return openers;
}

/**
 * Drop heredoc bodies, keeping the command line(s). Pasted code/text inside a
 * heredoc is not a shell exploration command. Quote, comment and arithmetic
 * contexts are respected so `<<` inside them never opens a phantom heredoc.
 */
export function stripHeredocBodies(command: string): string {
  const text = String(command ?? '');
  if (!text.includes('<<')) return text;
  const lines = text.split(/\r?\n/);
  const kept: string[] = [];
  const pending: HeredocOpener[] = [];
  const state: HeredocScanState = { quote: null, arithDepth: 0 };
  for (const line of lines) {
    if (pending.length > 0) {
      const current = pending[0];
      const candidate = current.stripTabs ? line.replace(/^\t+/, '') : line;
      if (candidate === current.delimiter) pending.shift();
      continue;
    }
    kept.push(line);
    pending.push(...scanHeredocOpeners(line, state));
  }
  return kept.join('\n');
}

/** Remove output redirects (`> file`) so write targets are not read as input. */
function stripOutputRedirects(command: string): string {
  return command.replace(/(^|[^<0-9])>>?\s*(?:"[^"]*"|'[^']*'|[^\s|;&]+)/g, '$1 ');
}

/**
 * Drop the workspace root prefix so EXCLUDE_DIR_RE only sees directories
 * inside the repo (an ancestor named `build` or `dist` must not exclude it).
 */
function stripRootPrefix(text: string, root?: string): string {
  if (!root) return text;
  const r = stripTrailingSlashes(String(root).replace(/\\/g, '/'));
  if (!r) return text;
  return text.split(`${r}/`).join('');
}

/** True when a shell command redirects stdout into a source file in the repo. */
export function writesSourceViaShell(command: string, root?: string): boolean {
  const cmd = stripHeredocBodies(String(command ?? ''));
  if (!cmd.trim()) return false;
  for (const m of cmd.matchAll(/>>?\s*(?:"([^"]+)"|'([^']+)'|([^\s|;&<>]+))/g)) {
    const target = (m[1] ?? m[2] ?? m[3] ?? '').replace(/^['"]|['"]$/g, '');
    if (!target) continue;
    if (/^(\/tmp|\/var\/folders|\/dev\/null)/.test(target)) continue;
    const rel = root ? toProjectRelative(target, root) : target;
    if (EXCLUDE_DIR_RE.test(rel)) continue;
    if (isCodeWritePath(target)) return true;
  }
  return false;
}

/**
 * Classify a shell command. Only code-exploration shapes are flagged; builds,
 * tests, git status and system commands stay allowed.
 */
export function classifyBash(command: string, root?: string): BashClassification {
  const raw = String(command ?? '');
  const cmd = stripHeredocBodies(raw);
  if (!cmd.trim()) return { violation: null, files: [] };
  const relCmd = stripRootPrefix(cmd, root);

  // The always-block .env rule sees heredoc bodies too: `bash <<'EOF'; cat .env`.
  if (splitShellTokens(raw).some((tok) => isSensitiveEnvToken(tok))) {
    return { violation: 'env', reason: 'accesses .env files', files: [] };
  }
  if (writesSourceViaShell(raw, root)) {
    return {
      violation: 'shell-write',
      reason: 'writes source files via shell redirection',
      files: [],
    };
  }
  if (/(^|[ |;&\n])git +stash( |\n|$)/.test(cmd)) return { violation: null, files: [] };
  if (/(^|[ |;&\n])git +show +(--[a-zA-Z=-]+ +)*stash@\{[0-9]+\}(:|\n|$| )/.test(cmd)) {
    return { violation: null, files: [] };
  }
  if (
    /(^|[ |;&\n])git +(show|blame|cat-file)( |\n|$)/.test(cmd) &&
    CODE_EXT_ANYWHERE_RE.test(cmd)
  ) {
    return {
      violation: 'git-show',
      reason: 'reads code files via git show/blame/cat-file',
      files: extractPathsFromCommand(cmd),
    };
  }
  if (/(^|[ |;&\n])git +log +.*(-p|--patch)( |\n|$)/.test(cmd) && CODE_EXT_ANYWHERE_RE.test(cmd)) {
    return {
      violation: 'git-log-p',
      reason: 'reads code diffs via git log -p',
      files: extractPathsFromCommand(cmd),
    };
  }
  if (/(^|[ |;&\n])git +diff( |\n|$)/.test(cmd) && CODE_EXT_ANYWHERE_RE.test(cmd)) {
    return {
      violation: 'git-diff',
      reason: 'reads code diffs via git diff',
      files: extractPathsFromCommand(cmd),
    };
  }
  if (
    /(^|[ |;&\n]|xargs +)(ls|find)( |\n|$)/.test(cmd) &&
    SOURCE_DIR_RE.test(cmd) &&
    !EXCLUDE_DIR_RE.test(relCmd) &&
    !SAFE_ROOT_RE.test(cmd)
  ) {
    return { violation: 'ls-find', reason: 'lists source directories via ls/find', files: [] };
  }
  const filtered = stripRunnerOutputPipes(cmd);
  if (isSafeBashCommand(filtered)) return { violation: null, files: [] };
  const readView = stripOutputRedirects(filtered);
  const relFiltered = stripRootPrefix(filtered, root);
  if (
    /(^|[ |;&\n]|xargs +)(grep|rg|find|cat|head|tail|less|more|awk|sed|bat|view|subl|code)( |\n|$)/.test(
      filtered,
    ) &&
    !EXCLUDE_DIR_RE.test(relFiltered) &&
    !SAFE_ROOT_RE.test(filtered) &&
    (CODE_EXT_ANYWHERE_RE.test(readView) || SOURCE_DIR_RE.test(readView))
  ) {
    return {
      violation: 'grep-cat',
      reason: 'searches or prints source files via shell',
      files: extractPathsFromCommand(filtered),
    };
  }
  if (/< +[^ ]+/.test(cmd) && CODE_EXT_ANYWHERE_RE.test(cmd)) {
    return { violation: 'stdin-redirect', reason: 'reads source via shell redirect', files: [] };
  }
  if (/(^|[ |;&\n])(ast-grep|sg|semgrep)( |\n|$)/.test(cmd) && !EXCLUDE_DIR_RE.test(relCmd)) {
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
