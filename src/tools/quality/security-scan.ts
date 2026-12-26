/**
 * Security Scanning — OWASP / CWE pattern-based detection.
 *
 * Phase 1: regex pattern matching against indexed file content.
 * Scans files in batches to avoid N+1; no DB queries per-line.
 */

import { readFileSync } from 'node:fs';
import path from 'node:path';
import type { Store } from '../../db/store.js';
import { err, ok, type TraceMcpResult, validationError } from '../../errors.js';

// ---------------------------------------------------------------------------
// Types
// ---------------------------------------------------------------------------

export type Severity = 'critical' | 'high' | 'medium' | 'low';

export type RuleName =
  | 'sql_injection'
  | 'xss'
  | 'command_injection'
  | 'path_traversal'
  | 'hardcoded_secrets'
  | 'insecure_crypto'
  | 'open_redirect'
  | 'ssrf'
  | 'all';

interface SecurityFinding {
  rule_id: string;
  rule_name: string;
  severity: Severity;
  file: string;
  line: number;
  column: number;
  snippet: string;
  fix: string;
  /** Optional diagnostic — populated when a finding survives interpolation analysis. */
  interpolation_source?: 'non_constant';
  /** Optional evidence string (e.g. "auth context: file path") for reviewers. */
  evidence?: string;
  /**
   * Confidence in the finding:
   *   - "high"   — pattern matched and no known safe shape detected,
   *   - "medium" — pattern matched but heuristics suggest a safer shape (downgraded),
   *   - "low"    — weakly grounded, likely false positive but kept for review.
   */
  confidence: 'low' | 'medium' | 'high';
}

export interface SecurityScanResult {
  files_scanned: number;
  findings: SecurityFinding[];
  summary: Record<Severity, number>;
  /**
   * Findings held back because their confidence was "low". Pass
   * `includeLowConfidence: true` to get them in `findings` instead.
   */
  suppressed_low_confidence: number;
  /** Advisory notes (e.g. `scope:"changed"` matched no git-changed files). */
  _warnings?: string[];
}

// ---------------------------------------------------------------------------
// Security rule definitions
// ---------------------------------------------------------------------------

interface SecurityPattern {
  regex: RegExp;
  languages: Set<string>;
}

interface SecurityRule {
  id: string;
  name: string;
  key: RuleName;
  severity: Severity;
  patterns: SecurityPattern[];
  falsePositiveFilters: RegExp[];
  fix: string;
}

const ALL_LANGUAGES = new Set([
  'typescript',
  'javascript',
  'python',
  'php',
  'ruby',
  'java',
  'csharp',
  'go',
  'rust',
  'kotlin',
  'scala',
  'swift',
]);

const JS_TS = new Set(['typescript', 'javascript']);
const PY = new Set(['python']);
const PHP = new Set(['php']);
const RUBY = new Set(['ruby']);
const JAVA = new Set(['java', 'kotlin', 'scala']);
const GO = new Set(['go']);

const RULES: SecurityRule[] = [
  // CWE-89: SQL Injection
  {
    id: 'CWE-89',
    name: 'SQL Injection',
    key: 'sql_injection',
    severity: 'critical',
    patterns: [
      // JS/TS: template literal in query
      { regex: /\.(query|exec|execute|raw|rawQuery)\s*\(\s*`[^`]*\$\{/g, languages: JS_TS },
      // JS/TS: string concatenation in query
      { regex: /\.(query|exec|execute|raw)\s*\(\s*['"][^'"]*['"]\s*\+/g, languages: JS_TS },
      // Python: f-string in execute
      { regex: /\.(execute|executemany|executescript)\s*\(\s*f["']/g, languages: PY },
      // Python: format() in execute
      { regex: /\.(execute|executemany)\s*\(\s*["'][^"']*["']\s*\.format\s*\(/g, languages: PY },
      // Python: % formatting in execute
      { regex: /\.(execute|executemany)\s*\(\s*["'][^"']*%s[^"']*["']\s*%/g, languages: PY },
      // PHP: variable interpolation in query
      { regex: /->query\s*\(\s*["'][^"']*\$[a-zA-Z_]/g, languages: PHP },
      // PHP: concatenation in query
      { regex: /->query\s*\(\s*["'].*\.\s*\$/g, languages: PHP },
      // Ruby: interpolation in query
      { regex: /\.(execute|query|select_all|find_by_sql)\s*\(\s*["'][^"']*#\{/g, languages: RUBY },
      // Java: concatenation in SQL
      {
        regex: /\.(executeQuery|executeUpdate|prepareStatement)\s*\(\s*["'][^"']*["']\s*\+/g,
        languages: JAVA,
      },
      // Go: Sprintf in query
      { regex: /\.(Query|Exec|QueryRow)\s*\(\s*fmt\.Sprintf\s*\(/g, languages: GO },
    ],
    falsePositiveFilters: [
      /parameterized|placeholder|\?\s*,|%s.*prepared/i,
      /prepared\s*statement/i,
      /\.test\.|\.spec\.|__tests__|test_|_test\./,
    ],
    fix: 'Use parameterized queries instead of string interpolation.',
  },

  // CWE-79: Cross-Site Scripting (XSS)
  {
    id: 'CWE-79',
    name: 'Cross-Site Scripting (XSS)',
    key: 'xss',
    severity: 'high',
    patterns: [
      // JS/TS: innerHTML assignment
      { regex: /\.innerHTML\s*=\s*(?!['"]<\/?(?:div|span|p|br)\s*\/?>['"])/g, languages: JS_TS },
      // JS/TS: dangerouslySetInnerHTML
      { regex: /dangerouslySetInnerHTML\s*=\s*\{\s*\{\s*__html\s*:/g, languages: JS_TS },
      // JS/TS: document.write with variable
      { regex: /document\.write\s*\([^)]*(?:\+|`|\$\{)/g, languages: JS_TS },
      // Vue: v-html directive
      { regex: /v-html\s*=\s*["'][^"']+["']/g, languages: JS_TS },
      // PHP: echo without escaping
      { regex: /<\?=\s*\$(?!_SERVER\['REQUEST_METHOD)/g, languages: PHP },
      // PHP: {!! !!} in Blade
      { regex: /\{!!\s*\$[^}]+!!\}/g, languages: PHP },
      // Ruby: raw in ERB
      { regex: /<%=\s*raw\s+/g, languages: RUBY },
      // Python: |safe filter in Jinja
      { regex: /\{\{\s*[^}]+\|\s*safe\s*\}\}/g, languages: PY },
      // Python: mark_safe
      { regex: /mark_safe\s*\(/g, languages: PY },
    ],
    falsePositiveFilters: [
      /DOMPurify|sanitize|escape|htmlspecialchars|strip_tags|bleach/i,
      /\.test\.|\.spec\.|__tests__/,
    ],
    fix: 'Sanitize output using DOMPurify, htmlspecialchars(), or framework escape helpers.',
  },

  // CWE-78: Command Injection
  {
    id: 'CWE-78',
    name: 'Command Injection',
    key: 'command_injection',
    severity: 'critical',
    patterns: [
      // JS/TS: exec/execSync with template literal
      { regex: /(?:exec|execSync|spawnSync)\s*\(\s*`[^`]*\$\{/g, languages: JS_TS },
      // JS/TS: exec with concatenation
      { regex: /(?:exec|execSync)\s*\(\s*['"][^'"]*['"]\s*\+/g, languages: JS_TS },
      // Python: os.system with f-string
      { regex: /os\.(?:system|popen)\s*\(\s*f["']/g, languages: PY },
      // Python: subprocess with shell=True
      { regex: /subprocess\.(?:call|run|Popen)\s*\([^)]*shell\s*=\s*True/g, languages: PY },
      // PHP: exec/system/passthru/shell_exec with variable
      {
        regex: /(?:exec|system|passthru|shell_exec|popen|proc_open)\s*\(\s*\$[a-zA-Z_]/g,
        languages: PHP,
      },
      // PHP: backtick operator with variable
      { regex: /`[^`]*\$[a-zA-Z_][^`]*`/g, languages: PHP },
      // Ruby: system with interpolation
      { regex: /(?:system|exec|%x)\s*(?:\(?\s*)?["'][^"']*#\{/g, languages: RUBY },
      // Go: exec.Command with user input (heuristic)
      { regex: /exec\.Command\s*\(\s*(?:fmt\.Sprintf|[a-z])/g, languages: GO },
    ],
    falsePositiveFilters: [
      /execFile|spawn\s*\(/i, // safe alternatives
      /\.test\.|\.spec\.|__tests__/,
      /shlex\.quote|escapeshellarg|shellescape/i,
      /\bdb\s*\.\s*exec\s*\(/i, // DB-handle .exec() (better-sqlite3, etc.) is not a shell exec API
    ],
    fix: 'Use execFile() with argument arrays, or sanitize/escape shell arguments.',
  },

  // CWE-22: Path Traversal
  {
    id: 'CWE-22',
    name: 'Path Traversal',
    key: 'path_traversal',
    severity: 'high',
    patterns: [
      // JS/TS: path.join with user input (req.params/req.query/req.body)
      {
        regex: /path\.(?:join|resolve)\s*\([^)]*(?:req\.|params\.|query\.|body\.)/g,
        languages: JS_TS,
      },
      // JS/TS: fs operations with template literal
      {
        regex: /fs\.(?:readFile|writeFile|unlink|readdir|stat|access)(?:Sync)?\s*\(\s*`[^`]*\$\{/g,
        languages: JS_TS,
      },
      // Python: open() with user-controlled path
      { regex: /open\s*\(\s*(?:request\.|f["']|os\.path\.join.*request)/g, languages: PY },
      // PHP: file operations with user input
      {
        regex:
          /(?:file_get_contents|fopen|readfile|include|require)\s*\(\s*\$_(?:GET|POST|REQUEST)/g,
        languages: PHP,
      },
    ],
    falsePositiveFilters: [
      /realpath|normalize|sanitize|validate.*path/i,
      /\.test\.|\.spec\.|__tests__/,
    ],
    fix: 'Validate and normalize paths; ensure they stay within the expected directory.',
  },

  // CWE-798: Hardcoded Secrets
  {
    id: 'CWE-798',
    name: 'Hardcoded Secret',
    key: 'hardcoded_secrets',
    severity: 'high',
    patterns: [
      // Generic: API key patterns
      {
        regex: /(?:api[_-]?key|apikey|api[_-]?secret)\s*[:=]\s*['"][a-zA-Z0-9_-]{20,}['"]/gi,
        languages: ALL_LANGUAGES,
      },
      // AWS access key
      { regex: /['"]AKIA[0-9A-Z]{16}['"]/g, languages: ALL_LANGUAGES },
      // Private key inline
      { regex: /-----BEGIN (?:RSA |EC |DSA )?PRIVATE KEY-----/g, languages: ALL_LANGUAGES },
      // Generic password assignment
      { regex: /(?:password|passwd|pwd)\s*[:=]\s*['"][^'"]{8,}['"]/gi, languages: ALL_LANGUAGES },
      // JWT/Bearer token
      {
        regex: /['"](?:eyJ[a-zA-Z0-9_-]{10,}\.eyJ[a-zA-Z0-9_-]{10,})['"]/g,
        languages: ALL_LANGUAGES,
      },
      // Stripe live key
      { regex: /['"]sk_live_[a-zA-Z0-9]{20,}['"]/g, languages: ALL_LANGUAGES },
      // Generic secret assignment
      {
        regex: /(?:secret|token)\s*[:=]\s*['"][a-zA-Z0-9_\-/+=]{20,}['"]/gi,
        languages: ALL_LANGUAGES,
      },
    ],
    falsePositiveFilters: [
      /process\.env|os\.environ|ENV\[|getenv|env\(|config\(/i,
      /placeholder|example|changeme|xxx|your[_-]?key|replace[_-]?me|todo/i,
      /\.test\.|\.spec\.|__tests__|fixture|mock|fake|dummy/i,
      /\.env\.|\.example|\.sample|\.template/i,
    ],
    fix: 'Move secrets to environment variables or a secrets manager.',
  },

  // CWE-327: Insecure Cryptography
  {
    id: 'CWE-327',
    name: 'Insecure Cryptography',
    key: 'insecure_crypto',
    severity: 'medium',
    patterns: [
      // MD5
      {
        regex: /(?:createHash|MessageDigest\.getInstance|hashlib\.)\s*\(\s*['"]md5['"]/gi,
        languages: ALL_LANGUAGES,
      },
      // SHA1
      {
        regex: /(?:createHash|MessageDigest\.getInstance|hashlib\.)\s*\(\s*['"]sha1?['"]/gi,
        languages: ALL_LANGUAGES,
      },
      // DES
      {
        regex: /(?:createCipher|Cipher\.getInstance)\s*\(\s*['"](?:des|des-ede|rc4)['"]/gi,
        languages: ALL_LANGUAGES,
      },
      // Math.random for crypto
      {
        regex: /Math\.random\s*\(\s*\).*(?:token|key|secret|password|nonce|salt)/gi,
        languages: JS_TS,
      },
      // Python random for crypto
      {
        regex: /random\.(?:random|randint|choice)\s*\(.*(?:token|key|secret|password)/gi,
        languages: PY,
      },
    ],
    falsePositiveFilters: [
      /checksum|etag|cache|hash.*file|content.?hash|fingerprint/i,
      /\.test\.|\.spec\.|__tests__/,
    ],
    fix: 'Use SHA-256+ for hashing, AES-256-GCM for encryption, and crypto.randomBytes for randomness.',
  },

  // CWE-601: Open Redirect
  {
    id: 'CWE-601',
    name: 'Open Redirect',
    key: 'open_redirect',
    severity: 'medium',
    patterns: [
      // JS/TS: redirect with user input
      {
        regex:
          /(?:res\.redirect|redirect|location\.href|window\.location)\s*(?:=|\()\s*(?:req\.|params\.|query\.)/g,
        languages: JS_TS,
      },
      // Python: redirect with request
      { regex: /redirect\s*\(\s*request\.(?:GET|POST|args|form)\s*(?:\.|\.get\()/g, languages: PY },
      // PHP: header Location with user input
      {
        regex: /header\s*\(\s*['"]Location:\s*['"]\s*\.\s*\$_(?:GET|POST|REQUEST)/g,
        languages: PHP,
      },
    ],
    falsePositiveFilters: [
      /allowedUrls|whitelist|safelist|validateUrl|isRelative|startsWith\s*\(\s*['"]\/['"]\)/i,
      /\.test\.|\.spec\.|__tests__/,
    ],
    fix: 'Validate redirect URLs against a whitelist or ensure they are relative paths.',
  },

  // CWE-918: Server-Side Request Forgery (SSRF)
  {
    id: 'CWE-918',
    name: 'Server-Side Request Forgery (SSRF)',
    key: 'ssrf',
    severity: 'high',
    patterns: [
      // JS/TS: fetch/axios with user input
      {
        regex:
          /(?:fetch|axios\.get|axios\.post|got|request)\s*\(\s*(?:req\.|params\.|query\.|body\.|`[^`]*\$\{)/g,
        languages: JS_TS,
      },
      // Python: requests with user input
      {
        regex: /requests\.(?:get|post|put|delete|patch)\s*\(\s*(?:request\.|f["'])/g,
        languages: PY,
      },
      // PHP: file_get_contents/curl with user input
      { regex: /(?:file_get_contents|curl_init)\s*\(\s*\$_(?:GET|POST|REQUEST)/g, languages: PHP },
      // Java: URL connection with user input
      { regex: /new\s+URL\s*\(\s*(?:request\.getParameter|params\.get)/g, languages: JAVA },
    ],
    falsePositiveFilters: [
      /allowedHosts|whitelist|validateUrl|isAllowed/i,
      /\.test\.|\.spec\.|__tests__/,
    ],
    fix: 'Validate and restrict target URLs; use allowlists for permitted hosts.',
  },
];

// ---------------------------------------------------------------------------
// Backward guard scan & scope utilities
// ---------------------------------------------------------------------------

/** How far above a sink to look for a guard or local assignment before giving up. */
const GUARD_WINDOW = 40;

/**
 * A line that opens a function/method body — the top of the block we scan.
 * Control-flow braces (`if`, `try`, `for`, …) do NOT stop the walk: a guard
 * normally sits above them, at the top of the enclosing function.
 * Matches JS/TS functions, methods, arrows, and Python def/class definitions.
 */
const BLOCK_OPENER_RE =
  /\bfunction\b|=>\s*\{|^\s*(?:async\s+)?def\s+[A-Za-z_]\w*\s*\(|^\s*class\s+[A-Za-z_]\w*|^\s*(?:(?:export|public|private|protected|static|async|readonly)\s+)*(?!if\b|for\b|while\b|switch\b|catch\b|do\b|return\b)[A-Za-z_$][\w$]*\s*\([^)]*\)\s*(?::[^={]*)?\{\s*$/;

/** `assertFoo(x)` / `invariant(x)` — a validator that throws on bad input. */
const ASSERT_CALL_RE = /\b(?:assert|invariant|ensure|require|validate|check)[A-Za-z_$]*\s*\(/;

/** A conditional that exits the block — `if (...) return|throw|continue`. */
const EXIT_RE = /\b(?:return|throw|continue|process\.exit)\b/;

function escapeForRegex(s: string): string {
  return s.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
}

// ---------------------------------------------------------------------------
// Light reaching-defs: resolve template-literal interpolations to constants
// ---------------------------------------------------------------------------

/**
 * Resolve an identifier in a file to a literal string by:
 * 1. Scanning backward within the enclosing function/method block for a local assignment.
 * 2. Scanning for a module-level (top-level, zero indentation) constant binding.
 *
 * Prevents cross-function name collisions where a local constant in one function
 * masks an untrusted parameter in another function (TRA-2900).
 */
function resolveStringBindingInFile(
  lines: string[],
  ident: string,
  fromLine: number,
): string | null {
  const escapedIdent = escapeForRegex(ident);
  const localAssignRe = new RegExp(
    `^\\s*(?:(?:const|let|var)\\s+)?${escapedIdent}\\s*(?::[^=]+)?=\\s*(['"\`])([^'"\`\\n]*?)\\1\\s*;?\\s*$`,
  );
  const localNonConstRe = new RegExp(`^\\s*(?:(?:const|let|var)\\s+)?${escapedIdent}\\s*[:=]`);

  // Scan backward within the enclosing function/method body up to BLOCK_OPENER_RE
  const stop = Math.max(0, fromLine - GUARD_WINDOW);
  for (let i = fromLine - 1; i >= stop; i--) {
    const line = lines[i];
    const m = localAssignRe.exec(line);
    if (m) {
      // Found assignment in the same block. Ensure ident is not reassigned between line i and fromLine.
      let clean = true;
      for (let k = i + 1; k < fromLine; k++) {
        if (localNonConstRe.test(lines[k])) {
          clean = false;
          break;
        }
      }
      if (clean) return m[2];
      return null;
    }
    // If assigned to non-literal or expression locally, fail closed.
    if (localNonConstRe.test(line)) {
      return null;
    }
    if (BLOCK_OPENER_RE.test(line)) {
      // Check if ident is a parameter in the function/method signature.
      const paramRe = new RegExp(`(?:\\(|,)\\s*${escapedIdent}\\s*(?:[,:=)]|$)`);
      if (paramRe.test(line)) {
        return null;
      }
      break;
    }
  }

  // Scan for module-level (top-level) constant binding.
  // In Python, module-level bindings must start at column 0 (no leading whitespace).
  // In JS/TS, module-level bindings must be at top level with export / const / let / var.
  // Indented assignments inside other functions must NEVER be matched as module constants.
  const topLevelConstRe = new RegExp(
    `^(?:(?:export\\s+)?(?:const|let|var)\\s+|)${escapedIdent}\\s*(?::[^=]+)?=\\s*(['"\`])([^'"\`\\n]*?)\\1\\s*;?\\s*$`,
  );
  const topLevelNonConstRe = new RegExp(
    `^(?:(?:export\\s+)?(?:const|let|var)\\s+|)${escapedIdent}\\s*[:=].*[\\$\\{\\+]`,
  );

  for (let i = 0; i < lines.length; i++) {
    const line = lines[i];
    if (/^\s/.test(line)) continue;

    const m = topLevelConstRe.exec(line);
    if (m) {
      for (let j = 0; j < lines.length; j++) {
        if (j !== i && !/^\s/.test(lines[j]) && topLevelNonConstRe.test(lines[j])) {
          return null;
        }
      }
      return m[2];
    }
  }

  return null;
}

/**
 * Hostnames considered safe SSRF targets — internal services or well-known SDK bases.
 */
const SSRF_HOST_SAFELIST = new Set<string>([
  'localhost',
  '127.0.0.1',
  '0.0.0.0',
  '::1',
  'api.anthropic.com',
  'api.openai.com',
  'api.cohere.ai',
  'api.voyageai.com',
  'api.mistral.ai',
  'api.groq.com',
  'generativelanguage.googleapis.com',
]);

function extractHostFromUrl(url: string): string | null {
  // Strip protocol; tolerate template literals where the host portion is literal.
  const stripped = url.replace(/^https?:\/\//i, '');
  const slashIdx = stripped.indexOf('/');
  const portIdx = stripped.indexOf(':');
  const end = [slashIdx, portIdx].filter((x) => x >= 0).sort((a, b) => a - b)[0];
  const host = (end != null ? stripped.slice(0, end) : stripped).trim().toLowerCase();
  if (!host || host.includes('${') || host.includes('$_')) return null;
  return host;
}

/**
 * Build a "candidate URL string" by substituting resolved interpolations into a
 * template-literal-shaped fragment of `line`. Returns null when any unresolved
 * `${...}` remains, otherwise returns the concatenated literal.
 */
function buildResolvedUrl(line: string, lines: string[], fromLine: number): string | null {
  // Pull the first backtick string from the line.
  const tickMatch = /`([^`]*)`/.exec(line);
  if (!tickMatch) return null;
  const tick = tickMatch[1];
  let out = '';
  let i = 0;
  while (i < tick.length) {
    if (tick[i] === '$' && tick[i + 1] === '{') {
      const end = tick.indexOf('}', i + 2);
      if (end === -1) return null;
      const expr = tick.slice(i + 2, end).trim();
      // Only accept bare identifiers.
      const idMatch = /^([A-Za-z_$][\w$]*)$/.exec(expr);
      if (!idMatch) return null;
      const resolved = resolveStringBindingInFile(lines, idMatch[1], fromLine);
      if (resolved == null) return null;
      out += resolved;
      i = end + 1;
    } else {
      out += tick[i];
      i++;
    }
  }
  return out;
}

/**
 * Decide whether a template-literal interpolation should be treated as a
 * compile-time constant for `command_injection`. Returns:
 *  - "constant" when every `${...}` resolves to a literal string,
 *  - "non_constant" otherwise.
 */
function classifyInterpolation(
  line: string,
  lines: string[],
  fromLine: number,
): 'constant' | 'non_constant' {
  const exprs = extractInterpolatedExprs(line);
  if (exprs.length === 0) return 'non_constant';
  for (const expr of exprs) {
    if (!isCompileTimeConstant(expr, lines, fromLine)) return 'non_constant';
  }
  return 'constant';
}

/**
 * Decide whether a Python f-string interpolation should be treated as a
 * compile-time constant for `command_injection` or `sql_injection`.
 */
function classifyPythonInterpolation(
  line: string,
  lines: string[],
  fromLine: number,
): 'constant' | 'non_constant' {
  const exprs = extractPythonFStringExprs(line);
  if (exprs.length === 0) return 'non_constant';
  for (const expr of exprs) {
    if (!isCompileTimeConstant(expr, lines, fromLine)) return 'non_constant';
  }
  return 'constant';
}

/** Module-location built-ins — fixed at build time, never attacker-controlled. */
const BUILD_TIME_IDENT_RE =
  /^(?:__dirname|__filename|__file__|import\.meta\.(?:dirname|filename|url))$/;

/**
 * True when `expr` evaluates to a value fixed at build time: a string literal,
 * `__dirname`/`__filename`, an identifier bound to a string literal, or a
 * `path.join`/`path.resolve` over those.
 */
function isCompileTimeConstant(expr: string, lines: string[], fromLine: number): boolean {
  const e = expr.trim();
  if (STRING_LITERAL_RE.test(e)) return true;
  if (BUILD_TIME_IDENT_RE.test(e)) return true;

  const call = /^(?:path\.)?(?:join|resolve|normalize)\s*\((.*)\)$/s.exec(e);
  if (call) {
    const args = call[1].trim();
    if (args === '') return true;
    // Bail on nested calls — splitting their arguments needs a real parser.
    if (/[A-Za-z_$][\w$.]*\s*\(/.test(args)) return false;
    return args.split(',').every((a) => isCompileTimeConstant(a, lines, fromLine));
  }

  const head = /^([A-Za-z_$][\w$]*)$/.exec(e);
  if (!head) return false;
  return resolveStringBindingInFile(lines, head[1], fromLine) != null;
}

/**
 * Decide whether an `insecure_crypto` SHA-1/MD5 finding is in a security-adjacent
 * context. Returns true when it should be reported.
 *
 * Heuristic — flag when:
 * - the file path contains a credential-related keyword
 *   (auth/password/token/signing/signature/hmac/secret/login/credential), OR
 * - the surrounding context calls a comparison/equality helper
 *   (compare/equals/timingSafeEqual/verify/validate) on the hash.
 *
 * Otherwise the hash is treated as content-addressable / cache-key and DROPPED.
 */
const SECURITY_PATH_KEYWORDS =
  /(?:auth|password|token|signing|signature|hmac|secret|login|credential|jwt|session|cookie|cipher|encrypt|decrypt)/i;
const SECURITY_USAGE_KEYWORDS =
  /(?:compare|equals|timingSafeEqual|verify|validate|authenticate)\s*\(/i;

function isWeakHashSecurityContext(
  filePath: string,
  contextWindow: string,
): {
  ok: boolean;
  evidence: string;
} {
  if (SECURITY_PATH_KEYWORDS.test(filePath)) {
    return { ok: true, evidence: `file path matches security keyword` };
  }
  if (SECURITY_USAGE_KEYWORDS.test(contextWindow)) {
    return { ok: true, evidence: `hash output used in equality/verify call` };
  }
  return { ok: false, evidence: '' };
}

// ---------------------------------------------------------------------------
// Comment stripper (lossy on comments, preserves strings + line count)
// ---------------------------------------------------------------------------

/**
 * Replace comment contents with spaces while preserving string literals and
 * line numbering. Returns an array parallel to the original lines.
 *
 * Handles:
 *  - C-style `// line comments` to end-of-line.
 *  - C-style `/* block comments *\/` across multiple lines.
 *  - Single, double, and backtick strings (with backslash escapes).
 *
 * Backticks: nested `${...}` may itself contain backticks; we do not recurse,
 * but we treat the outer backtick as a normal string scope, which is enough for
 * comment skipping. String contents are preserved verbatim so regex detectors
 * that target string literals (SQL, exec, fetch URLs) keep working.
 *
 * Regex literals are recognised and skipped whole. Without this a pattern such
 * as /['"`]/ leaves the scanner stuck in "inside a string" state for the rest of
 * the file, so every later comment survives stripping and can raise a finding.
 */

/** Tokens after which a `/` starts a regex literal rather than a division. */
const REGEX_PRECEDING_KEYWORD =
  /(?:^|[^\w$.])(?:return|typeof|case|in|of|do|else|yield|await|new|delete|void|instanceof)\s*$/;

/**
 * Scan a regex literal starting at `source[start] === '/'`. Returns the index
 * just past the closing delimiter and its flags, or -1 when the literal does not
 * terminate on the same line (in which case the `/` was a division operator).
 */
function scanRegexLiteral(source: string, start: number): number {
  let i = start + 1;
  let inClass = false;
  while (i < source.length) {
    const ch = source[i];
    if (ch === '\n') return -1;
    if (ch === '\\') {
      i += 2;
      continue;
    }
    if (inClass) {
      if (ch === ']') inClass = false;
    } else if (ch === '[') {
      inClass = true;
    } else if (ch === '/') {
      i++;
      while (i < source.length && /[a-z]/.test(source[i])) i++;
      return i;
    }
    i++;
  }
  return -1;
}

function stripCommentsKeepStrings(source: string): string {
  const len = source.length;
  const out: string[] = new Array(len);
  let i = 0;
  let inLine = false;
  let inBlock = false;
  let stringDelim: string | null = null;
  /** Last non-whitespace character emitted outside comments/strings. */
  let prev = '';
  let prevIdx = -1;
  while (i < len) {
    const ch = source[i];
    const next = source[i + 1];

    if (inLine) {
      // Drop comment chars but keep newline.
      out[i] = ch === '\n' ? '\n' : ' ';
      if (ch === '\n') inLine = false;
      i++;
      continue;
    }

    if (inBlock) {
      if (ch === '*' && next === '/') {
        out[i] = ' ';
        out[i + 1] = ' ';
        i += 2;
        inBlock = false;
        continue;
      }
      out[i] = ch === '\n' ? '\n' : ' ';
      i++;
      continue;
    }

    if (stringDelim !== null) {
      out[i] = ch;
      if (ch === '\\' && i + 1 < len) {
        out[i + 1] = source[i + 1];
        i += 2;
        continue;
      }
      if (ch === stringDelim) {
        stringDelim = null;
      }
      i++;
      continue;
    }

    // Not inside a comment or string.
    if (ch === '/' && next === '/') {
      out[i] = ' ';
      out[i + 1] = ' ';
      i += 2;
      inLine = true;
      continue;
    }
    if (ch === '/' && next === '*') {
      out[i] = ' ';
      out[i + 1] = ' ';
      i += 2;
      inBlock = true;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') {
      stringDelim = ch;
      out[i] = ch;
      prev = ch;
      prevIdx = i;
      i++;
      continue;
    }
    if (ch === '/') {
      // Regex literal vs. division: a `/` can only start a regex where an
      // expression may start — after an operator, an opening bracket, a
      // statement separator, or one of the keywords above.
      const isRegexStart =
        prevIdx === -1 ||
        '(,=:[!&|?{};+-*%~^<>'.includes(prev) ||
        REGEX_PRECEDING_KEYWORD.test(source.slice(Math.max(0, prevIdx - 12), prevIdx + 1));
      if (isRegexStart) {
        const end = scanRegexLiteral(source, i);
        if (end !== -1) {
          for (let k = i; k < end; k++) out[k] = source[k];
          prev = '/';
          prevIdx = end - 1;
          i = end;
          continue;
        }
      }
    }
    out[i] = ch;
    if (!/\s/.test(ch)) {
      prev = ch;
      prevIdx = i;
    }
    i++;
  }
  return out.join('');
}

// ---------------------------------------------------------------------------
// Safe-shape detectors (used to drop/downgrade common FP shapes)
// ---------------------------------------------------------------------------

/**
 * Local-path roots commonly used to anchor `path.resolve(root, x)` against a
 * known directory. Path Traversal findings whose first argument is one of these
 * identifiers are downgraded — the resolved path is still bound to `root`'s
 * tree (the caller is expected to validate that staying-within-root via
 * realpath/normalize, but this is the SAFE pattern, not the dangerous one).
 */
const PATH_ROOT_ANCHORS = new Set<string>([
  'projectRoot',
  'projectDir',
  'absRoot',
  'workspaceRoot',
  'cwd',
  '__dirname',
  'baseDir',
  'rootDir',
]);

/**
 * `os.getpid()` / `os.getppid()` — the running process's own PID, sourced
 * from the kernel, never from request/user input. An f-string whose only
 * interpolations resolve to this call cannot carry attacker-controlled path
 * segments, no matter what literal text surrounds it (e.g. `/proc/{os.getpid()}/status`).
 */
const PY_SELF_PID_EXPR_RE = /^os\.(?:getpid|getppid)\(\)$/;

/**
 * Identifier names commonly used to hold a hardcoded `http://localhost:N` /
 * `http://127.0.0.1:N` URL base. SSRF findings whose interpolated base resolves
 * to such a literal are downgraded.
 */
const SSRF_BASE_IDENT_RE =
  /^(?:BASE|API|URL|BASE_URL|API_BASE|baseUrl|apiBase|apiUrl|apiEndpoint|endpoint|daemonUrl|url|base|api)$/i;

const LOCAL_URL_LITERAL_RE = /^https?:\/\/(?:localhost|127\.0\.0\.1|0\.0\.0\.0|\[::1\])(?::\d+)?/i;

/**
 * Extract the full expression of each `${...}` interpolation on `line`.
 * Only dotted identifier chains are returned (`this.table`, `pid`, `n.id`);
 * anything else (a call, an operator expression) yields the raw trimmed text.
 */
function extractInterpolatedExprs(line: string): string[] {
  const exprs: string[] = [];
  for (let i = 0; i < line.length - 1; i++) {
    if (line[i] !== '$' || line[i + 1] !== '{') continue;
    let depth = 1;
    let j = i + 2;
    while (j < line.length && depth > 0) {
      if (line[j] === '{') depth++;
      else if (line[j] === '}') depth--;
      if (depth === 0) break;
      j++;
    }
    if (depth !== 0) {
      exprs.push(line.slice(i + 2).trim() || '<unclosed>');
      break;
    }
    exprs.push(line.slice(i + 2, j).trim());
    i = j;
  }
  return exprs;
}

/**
 * Extract interpolated expressions inside Python f-strings `{expr}`.
 * Ignores escaped `{{` and `}}` and splits format specifiers (e.g. `{val:.2f}`).
 */
function extractPythonFStringExprs(line: string): string[] {
  const exprs: string[] = [];
  let i = 0;
  while (i < line.length) {
    if (line[i] === '{' && line[i + 1] === '{') {
      i += 2;
      continue;
    }
    if (line[i] === '}') {
      if (line[i + 1] === '}') i++;
      i++;
      continue;
    }
    if (line[i] === '{') {
      let depth = 1;
      let j = i + 1;
      while (j < line.length && depth > 0) {
        if (line[j] === '{') depth++;
        else if (line[j] === '}') depth--;
        if (depth === 0) break;
        j++;
      }
      if (depth === 0) {
        let expr = line.slice(i + 1, j).trim();
        const colonIdx = expr.indexOf(':');
        if (colonIdx !== -1 && !expr.includes('(') && !expr.includes('{')) {
          expr = expr.slice(0, colonIdx).trim();
        }
        if (expr) exprs.push(expr);
        i = j + 1;
        continue;
      }
    }
    i++;
  }
  return exprs;
}

/**
 * Check if a PHP variable passed to a shell execution function was assigned
 * using escapeshellarg() or escapeshellcmd() within the enclosing block.
 */
function hasPhpEscapedShellAssignment(lines: string[], fromLine: number, varName: string): boolean {
  const stop = Math.max(0, fromLine - GUARD_WINDOW);
  const assignRe = new RegExp(`^\\s*${escapeForRegex(varName)}\\s*=`);
  for (let i = fromLine - 1; i >= stop; i--) {
    const line = lines[i];
    if (assignRe.test(line)) {
      const stmt = lines.slice(i, Math.min(lines.length, i + 10)).join('\n');
      if (/escapeshellarg|escapeshellcmd/i.test(stmt)) {
        return true;
      }
    }
    if (BLOCK_OPENER_RE.test(line)) break;
  }
  return false;
}

/**
 * Check if a table identifier is assigned via a qualified_table(...) helper
 * within the enclosing function/method.
 */
function isQualifiedTableBinding(lines: string[], ident: string, fromLine: number): boolean {
  if (!/^[A-Za-z_$][\w$]*$/.test(ident)) return false;
  const re = new RegExp(`^\\s*${escapeForRegex(ident)}\\s*=\\s*qualified_table\\s*\\(`);
  const stop = Math.max(0, fromLine - GUARD_WINDOW);
  for (let i = fromLine - 1; i >= stop; i--) {
    if (re.test(lines[i])) return true;
    if (BLOCK_OPENER_RE.test(lines[i])) break;
  }
  return false;
}

/**
 * Walk backwards from `fromLine` through the enclosing block looking for a
 * validator applied to `expr`. Recognised shapes:
 *   - `assertSafeX(expr)` / `validateX(expr)` — a throwing assertion,
 *   - `if (... expr ...) return|throw|continue` — an early-exit guard.
 *
 * Heuristic by design: it proves a developer checked this value on this path,
 * not that the check is sufficient. Used to suppress findings, never to raise
 * severity.
 */
function hasGuardAbove(lines: string[], fromLine: number, expr: string): boolean {
  if (!/^[A-Za-z_$][\w$]*(?:\.[\w$]+)*$/.test(expr)) return false;
  const mention = new RegExp(`(?:^|[^\\w$.])${escapeForRegex(expr)}(?![\\w$])`);
  const stop = Math.max(0, fromLine - GUARD_WINDOW);
  for (let i = fromLine - 1; i >= stop; i--) {
    const line = lines[i];
    if (mention.test(line)) {
      if (ASSERT_CALL_RE.test(line)) return true;
      // `if (...)` whose body exits — on the same line or the next two.
      if (/\bif\s*\(/.test(line)) {
        const tail = lines.slice(i, Math.min(lines.length, i + 3)).join('\n');
        if (EXIT_RE.test(tail)) return true;
      }
    }
    if (BLOCK_OPENER_RE.test(line)) break;
  }
  return false;
}

// ---------------------------------------------------------------------------
// Origin classification — config-derived values are not remote input
// ---------------------------------------------------------------------------

/** Roots that mean "the operator's own configuration", not remote input. */
const CONFIG_ROOT_RE = /^(?:this\.|self\.)?(?:cfg|config|settings|options|opts|env|process)\b/;

/** Tokens that mark a value as reaching the process from outside. */
const UNTRUSTED_TOKEN_RE = /\b(?:req|request|body|params|query|argv|stdin|payload|incoming)\b/;

/**
 * True when `expr` is a call whose every argument is a string literal or a
 * config-rooted member access — e.g. `modelUrl(this.cfg, this.model, 'x')`.
 */
function isConfigDerivedCall(expr: string): boolean {
  const m = /^[A-Za-z_$][\w$]*(?:\.[\w$]+)*\s*\((.*)\)$/s.exec(expr);
  if (!m) return false;
  const args = m[1].trim();
  if (args === '') return true;
  if (args.includes('(') || args.includes(')')) return false; // nested calls — give up
  return args.split(',').every((raw) => {
    const arg = raw.trim();
    if (/^(['"`]).*\1$/.test(arg)) return true;
    if (UNTRUSTED_TOKEN_RE.test(arg)) return false;
    return CONFIG_ROOT_RE.test(arg) || /^this\.[\w$.]+$/.test(arg);
  });
}

/**
 * True when `expr` is a `for (const expr of ARR)` loop variable whose array is
 * declared locally in the same file and carries no untrusted-source token.
 */
function isLocalLoopVariable(lines: string[], fromLine: number, expr: string): boolean {
  if (!/^[A-Za-z_$][\w$]*$/.test(expr)) return false;
  const loopRe = new RegExp(
    `for\\s*\\(\\s*(?:const|let|var)\\s+${escapeForRegex(expr)}\\s+of\\s+([A-Za-z_$][\\w$.]*)`,
  );
  const stop = Math.max(0, fromLine - GUARD_WINDOW);
  for (let i = fromLine; i >= stop; i--) {
    const m = loopRe.exec(lines[i]);
    if (!m) continue;
    const arr = m[1].split('.')[0];
    if (UNTRUSTED_TOKEN_RE.test(m[1])) return false;
    const declRe = new RegExp(`(?:const|let|var)\\s+${escapeForRegex(arr)}\\s*(?::[^=]+)?=(.*)$`);
    for (let j = 0; j < lines.length; j++) {
      const d = declRe.exec(lines[j]);
      if (d) return !UNTRUSTED_TOKEN_RE.test(d[1]);
    }
    return false;
  }
  return false;
}

// ---------------------------------------------------------------------------
// Escaper recognition
// ---------------------------------------------------------------------------

/**
 * A whole-expression string literal. Each quote style is matched against its own
 * delimiter, so `'<span style="x">'` — a single-quoted string carrying double
 * quotes — still counts as a literal.
 */
const STRING_LITERAL_RE = /^(?:'(?:[^'\\]|\\.)*'|"(?:[^"\\]|\\.)*"|`(?:[^`$\\]|\\.)*`)$/;

/** A call whose name marks it as an output escaper for its argument. */
const ESCAPER_CALL_RE =
  /^(?:[A-Za-z_$][\w$]*\.)*(?:esc|escape|escapeHtml|escapeHTML|htmlEscape|sanitize|sanitise|sanitizeHtml|DOMPurify|encodeURI|encodeURIComponent|htmlspecialchars)[A-Za-z_$]*\s*\(/;

/**
 * Split a JS expression on top-level `+`, ignoring `+` inside strings,
 * parentheses, brackets, or template interpolations.
 */
function splitTopLevelConcat(expr: string): string[] {
  const parts: string[] = [];
  let depth = 0;
  let delim: string | null = null;
  let start = 0;
  for (let i = 0; i < expr.length; i++) {
    const ch = expr[i];
    if (delim) {
      if (ch === '\\') i++;
      else if (ch === delim) delim = null;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') delim = ch;
    else if (ch === '(' || ch === '[' || ch === '{') depth++;
    else if (ch === ')' || ch === ']' || ch === '}') depth--;
    else if (ch === '+' && depth === 0) {
      parts.push(expr.slice(start, i).trim());
      start = i + 1;
    }
  }
  parts.push(expr.slice(start).trim());
  return parts.filter((p) => p !== '');
}

/** True when every operand of a concatenation is a literal or an escaper call. */
function isFullyEscapedConcat(expr: string): boolean {
  const parts = splitTopLevelConcat(expr);
  if (parts.length === 0) return false;
  for (const part of parts) {
    if (STRING_LITERAL_RE.test(part)) continue;
    if (ESCAPER_CALL_RE.test(part)) continue;
    // A parenthesised ternary whose branches are all safe — e.g.
    // `(n.repo ? '<b>' + esc(n.repo) + '</b>' : '')`.
    const ternary = /^\((.*)\)$/s.exec(part);
    if (ternary) {
      const q = ternary[1].indexOf('?');
      if (q !== -1) {
        const branches = ternary[1].slice(q + 1);
        const colon = splitTernaryBranches(branches);
        if (colon && colon.every((b) => isFullyEscapedConcat(b.trim()))) continue;
      }
    }
    return false;
  }
  return true;
}

/** Split `a : b` of a ternary tail on the top-level `:`. */
function splitTernaryBranches(tail: string): [string, string] | null {
  let depth = 0;
  let delim: string | null = null;
  for (let i = 0; i < tail.length; i++) {
    const ch = tail[i];
    if (delim) {
      if (ch === '\\') i++;
      else if (ch === delim) delim = null;
      continue;
    }
    if (ch === '"' || ch === "'" || ch === '`') delim = ch;
    else if (ch === '(' || ch === '[' || ch === '{') depth++;
    else if (ch === ')' || ch === ']' || ch === '}') depth--;
    else if (ch === ':' && depth === 0) return [tail.slice(0, i), tail.slice(i + 1)];
  }
  return null;
}

/** Identify XSS `innerHTML = ...` shapes that are safe by construction. */
function classifyInnerHtmlAssignment(
  line: string,
  lines?: string[],
  fromLine?: number,
): { safe: true } | { safe: false; confidence: 'high' | 'medium' } {
  // Extract the RHS after `innerHTML =`, continuing across lines until the
  // statement terminates — the assignment is commonly a multi-line concat.
  const m = /\.innerHTML\s*=\s*(.+?);?\s*$/.exec(line);
  if (!m) return { safe: false, confidence: 'high' };
  let rhs = m[1].trim();
  if (lines && fromLine != null && !/;\s*$/.test(line)) {
    for (let i = fromLine + 1; i < Math.min(lines.length, fromLine + 15); i++) {
      const cont = lines[i];
      rhs += ` ${cont.trim().replace(/;\s*$/, '')}`;
      if (/;\s*$/.test(cont.trimEnd())) break;
      if (cont.trim() === '' || /^\s*\}/.test(cont)) break;
    }
    rhs = rhs.trim();
  }

  // Every non-literal operand of the concatenation passes through an escaper.
  if (isFullyEscapedConcat(rhs)) return { safe: true };

  // Literal-only string (no interpolation, no concat).
  // Examples: innerHTML = '', innerHTML = "<div></div>", innerHTML = `static`.
  if (STRING_LITERAL_RE.test(rhs)) return { safe: true };

  // Sanitizer call on the immediate RHS (covers `esc(x)`, `DOMPurify.sanitize(x)`,
  // `encodeURI(x)`, `encodeURIComponent(x)`).
  if (
    /^(?:[A-Za-z_$][\w$]*\.)*(?:esc|sanitize|DOMPurify|escapeHtml|encodeURI|encodeURIComponent)\s*\(/.test(
      rhs,
    )
  ) {
    return { safe: true };
  }

  return { safe: false, confidence: 'high' };
}

/**
 * Classify a Path Traversal finding. Returns:
 *  - { drop: true } when the call is clearly a safe path-join against a known root
 *  - { drop: false, downgrade: true } when the first argument is a known root
 *    anchor (still flagged but at lower severity for review),
 *  - { drop: false, downgrade: false } otherwise.
 */
function classifyPathResolve(line: string): { drop: true } | { drop: false; downgrade: boolean } {
  // Capture the first argument identifier of path.join/path.resolve.
  const m = /path\.(?:join|resolve)\s*\(\s*([A-Za-z_$][\w$]*)\s*,/.exec(line);
  if (!m) return { drop: false, downgrade: false };
  if (PATH_ROOT_ANCHORS.has(m[1])) return { drop: false, downgrade: true };
  return { drop: false, downgrade: false };
}

/**
 * Extract the full `fn(...)` call text starting at `startIndex` by balancing
 * parens. Scopes a per-call check to the call that actually matched, so it
 * can't bleed into a second, unrelated call later on the same line.
 */
function extractCallText(line: string, startIndex: number): string {
  const openIdx = line.indexOf('(', startIndex);
  if (openIdx === -1) return line.slice(startIndex);
  let depth = 0;
  let i = openIdx;
  for (; i < line.length; i++) {
    if (line[i] === '(') depth++;
    else if (line[i] === ')') {
      depth--;
      if (depth === 0) {
        i++;
        break;
      }
    }
  }
  return line.slice(startIndex, i);
}

/**
 * Only treat `os` as the stdlib module when the whole file has a plain import
 * and no other references to that name besides PID calls. Any other `os`
 * token might be a binding (including an outer scope, annotated assignment,
 * import alias, or loop target), so the finding keeps its original severity.
 * Dynamic namespace writes and star imports also prevent the downgrade.
 */
function isOsBoundToModule(lines: string[]): boolean {
  const imports = lines.filter((line) => line === 'import os');
  if (imports.length !== 1) return false;
  const source = lines.filter((line) => line !== 'import os').join('\n');
  if (/\b(?:exec|eval|globals|locals)\s*\(|\bimport\s+\*/.test(source)) return false;
  const otherUses = source.replace(/\bos\.get(?:p)?pid\(\)/g, '');
  return !/\bos\b/.test(otherUses);
}

/**
 * First top-level argument of a `fn(...)` call text — balances parens and
 * skips commas/parens inside string literals — or null if the call has no
 * arguments. Used to isolate `open()`'s path argument from a trailing
 * second argument (e.g. the file mode).
 */
function extractFirstCallArg(callText: string): string | null {
  const openIdx = callText.indexOf('(');
  if (openIdx === -1) return null;
  let depth = 0;
  let quote: string | null = null;
  const start = openIdx + 1;
  for (let i = openIdx; i < callText.length; i++) {
    const ch = callText[i];
    if (quote) {
      if (ch === '\\') {
        i++;
      } else if (ch === quote) {
        quote = null;
      }
      continue;
    }
    if (ch === "'" || ch === '"') {
      quote = ch;
      continue;
    }
    if (ch === '(') {
      depth++;
      continue;
    }
    if (ch === ')') {
      depth--;
      if (depth === 0) return callText.slice(start, i).trim() || null;
      continue;
    }
    if (ch === ',' && depth === 1) {
      return callText.slice(start, i).trim() || null;
    }
  }
  return null;
}

/**
 * True when `argText` is a single Python f-string literal with nothing
 * concatenated before or after it (e.g. rejects `f'/proc/{os.getpid()}/' +
 * request.path`, where the untrusted suffix sits outside the `{...}`
 * placeholders extractPythonFStringExprs looks at).
 */
function isBareFString(argText: string): boolean {
  const m = /^f(['"])/.exec(argText);
  if (!m) return false;
  const quote = m[1];
  let i = 2;
  while (i < argText.length) {
    const ch = argText[i];
    if (ch === '\\') {
      i += 2;
      continue;
    }
    if (ch === quote) {
      i++;
      break;
    }
    if (ch === '{') {
      let depth = 1;
      i++;
      while (i < argText.length && depth > 0) {
        if (argText[i] === '{') depth++;
        else if (argText[i] === '}') depth--;
        i++;
      }
      continue;
    }
    i++;
  }
  return i === argText.length;
}

/**
 * True when every `{...}` placeholder in a Python f-string passed to `open()`
 * resolves to `os.getpid()` / `os.getppid()` — the process's own PID, which
 * is never attacker-controlled — the f-string is the ENTIRE path argument
 * (not concatenated with anything untrusted, e.g. `+ request.path`) — AND
 * `os` is provably the stdlib module in scope (not shadowed by a
 * parameter/local, e.g. `def read(os): ...`). Used to downgrade
 * `open(f'/proc/{os.getpid()}/...')` off `high`/`critical` without losing
 * the finding for real path traversal.
 */
function isPythonProcSelfPidOpen(callText: string, lines: string[]): boolean {
  if (!/open\s*\(\s*f["']/.test(callText)) return false;
  const firstArg = extractFirstCallArg(callText);
  if (!firstArg || !isBareFString(firstArg)) return false;
  const exprs = extractPythonFStringExprs(firstArg);
  return (
    exprs.length > 0 &&
    exprs.every((e) => PY_SELF_PID_EXPR_RE.test(e.trim())) &&
    isOsBoundToModule(lines)
  );
}

/**
 * Classify an SSRF `fetch(\`${X}/...\`)` shape. Returns "local" when the
 * interpolated base ident is bound to a localhost URL literal, "downgrade"
 * when the base ident matches the SSRF_BASE_IDENT pattern but cannot be
 * resolved, otherwise null (no special treatment).
 */
function classifySsrfTemplate(
  line: string,
  lines: string[],
  fromLine: number,
): 'local' | 'fixed_authority' | 'config' | 'downgrade' | null {
  if (hasFixedAuthority(line, lines, fromLine)) return 'fixed_authority';
  const exprs = extractInterpolatedExprs(line);
  // Pull the first ${IDENT} in the line.
  const m = /\$\{\s*([A-Za-z_$][\w$]*)\s*\}/.exec(line);
  if (m) {
    const ident = m[1];
    const resolved = resolveStringBindingInFile(lines, ident, fromLine);
    if (resolved && LOCAL_URL_LITERAL_RE.test(resolved)) return 'local';
    if (SSRF_BASE_IDENT_RE.test(ident)) return 'downgrade';
  }
  if (exprs.length > 0 && exprs.every((e) => isConfigDerivedCall(e) || CONFIG_ROOT_RE.test(e))) {
    return 'config';
  }
  return null;
}

/**
 * True when the URL's authority (scheme + host + port) is fully determined
 * before the first interpolation, so no interpolated value can redirect the
 * request to another host. Two shapes qualify:
 *
 *   fetch(`https://api.example.com/v1/${id}`)   — literal host, `/` before ${
 *   fetch(`${BASE_URL}/v1/${id}`)               — BASE_URL resolves to a URL
 *                                                 literal and `/` follows `}`
 *
 * `fetch(\`https://\${host}/x\`)` and `fetch(\`\${BASE}.evil.com\`)` do NOT
 * qualify — the interpolation reaches the authority.
 */
function hasFixedAuthority(line: string, lines: string[], fromLine: number): boolean {
  const tick = /`([^`]*)`/.exec(line);
  if (!tick) return false;
  const tpl = tick[1];
  const first = tpl.indexOf('${');
  if (first === -1) return false;

  // Case 1: the template starts with a literal scheme://host/ prefix.
  if (/^https?:\/\/[^${\s/?#]+[/?#]/.test(tpl.slice(0, first + 2))) return true;

  // Case 2: the template opens with ${IDENT} bound to a URL literal, and the
  // character right after the closing brace closes the authority.
  if (first !== 0) return false;
  const close = tpl.indexOf('}');
  if (close === -1) return false;
  const ident = tpl.slice(2, close).trim();
  if (!/^[A-Za-z_$][\w$]*$/.test(ident)) return false;
  const resolved = resolveStringBindingInFile(lines, ident, fromLine);
  if (!resolved || !/^https?:\/\/[^/]+/.test(resolved)) return false;
  const after = tpl[close + 1] ?? '';
  return resolved.endsWith('/') || after === '/' || after === '?' || after === '#' || after === '';
}

/**
 * Identify low-risk command_injection shapes. Returns one of:
 *  - "open"     — GUI file-open commands (open/xdg-open/start) with a path arg,
 *  - "which"    — `which X` lookup (read-only PATH probe),
 *  - "taskkill" — Windows `taskkill /PID X` with a literal process.pid or numeric literal arg,
 *  - "ps"       — POSIX `ps ... -p X` with a literal process.pid or numeric literal arg,
 *  - null       — no known safe shape.
 */
function isSafeCallTail(tail: string): boolean {
  const trimmed = tail.trim();
  if (trimmed === '') return true;
  // If there is a second argument, it must be a closed options object literal on the same line
  const match = /^\s*,\s*\{([^}]*)\}\s*$/.exec(trimmed);
  if (!match) return false;

  // Fail-closed on spread operators, computed keys, escape sequences, or interpolations
  if (
    trimmed.includes('...') ||
    trimmed.includes('[') ||
    trimmed.includes('\\') ||
    trimmed.includes('${')
  ) {
    return false;
  }
  // Options must not configure a custom shell or environment
  if (/\b(?:shell|env)\b/i.test(trimmed)) return false;

  const inner = match[1].trim();
  if (inner === '') return true;

  // Every option entry must be a strict `key: <literal>` pair.
  // Variables (e.g. { cwd: dir }), shorthand properties ({ dir }), and expressions are strictly rejected.
  const entries = inner
    .split(',')
    .map((e) => e.trim())
    .filter(Boolean);
  for (const entry of entries) {
    const colonIdx = entry.indexOf(':');
    if (colonIdx === -1) {
      // Shorthand property like { dir } -> variable reference, fail closed!
      return false;
    }
    const key = entry.slice(0, colonIdx).trim();
    const val = entry.slice(colonIdx + 1).trim();

    // Key must be an unquoted identifier or single/double-quoted string
    if (!/^[a-zA-Z_$][\w$]*$|^'[^']*'$|^"[^"]*"$/.test(key)) return false;
    if (/\b(?:shell|env)\b/i.test(key)) return false;

    // Value must be a literal (string, number, boolean, null, undefined) directly in the call
    const isStringLiteral = /^'[^']*'$|^"[^"]*"$/.test(val);
    const isNumberLiteral = /^-?\d+(?:\.\d+)?$/.test(val);
    const isBooleanLiteral = /^(?:true|false)$/.test(val);
    const isNullOrUndefined = /^(?:null|undefined)$/.test(val);

    if (!isStringLiteral && !isNumberLiteral && !isBooleanLiteral && !isNullOrUndefined) {
      // Variable reference or non-literal value -> fail closed!
      return false;
    }
  }

  return true;
}

function classifyCommandInjection(line: string): 'open' | 'which' | 'taskkill' | 'ps' | null {
  // Fail-closed if multiple command execution sinks appear on the same line.
  // A safe invocation must be an isolated call; multiple sinks on one line
  // could mask a critical injection on the same line.
  // Matched without word-boundary anchor so any variation (execSync, safeexec, _exec)
  // is counted as a sink call, avoiding desync with detection patterns.
  // Also recognizes optional-chaining calls like exec?.( or execSync?.(
  const sinkCalls = line.match(/(?:exec|execSync|spawnSync)\s*(?:\?\.)?\s*\(/g);
  if (sinkCalls && sinkCalls.length > 1) {
    return null;
  }

  // Match fixed-verb GUI openers with a single, closed template literal argument.
  const openMatch =
    /(?<![\w$])(?:exec|execSync|spawnSync)\s*\(\s*`(?:open|xdg-open|start "")\s+[^`]*`([^;)]*)\)/.exec(
      line,
    );
  if (openMatch && isSafeCallTail(openMatch[1])) {
    return 'open';
  }

  // `which X` — only literal string argument in closed template literal is demoted.
  // Variables are never demoted as they can carry untrusted user input regardless of variable name.
  const whichMatch =
    /(?<![\w$])(?:exec|execSync|spawnSync)\s*\(\s*`which\s+\$\{\s*['"][a-zA-Z0-9_.-]+['"]\s*\}`([^;)]*)\)/.exec(
      line,
    );
  if (whichMatch && isSafeCallTail(whichMatch[1])) {
    return 'which';
  }

  // taskkill /PID X — strictly process.pid or numeric literal, single closed template literal argument.
  // Case-insensitive /i flag is omitted so ${process.pid} is strictly case-sensitive.
  const taskkillMatch =
    /(?<![\w$])(?:exec|execSync|spawnSync)\s*\(\s*`taskkill\s+[^`$]*\/(?:PID|pid)\s+\$\{(?:process\.pid|-?\d+)\}[^`$]*`([^;)]*)\)/.exec(
      line,
    );
  if (taskkillMatch && isSafeCallTail(taskkillMatch[1])) {
    return 'taskkill';
  }

  // ps ... -p/--pid X — strictly process.pid or numeric literal, single closed template literal argument.
  const psMatch =
    /(?<![\w$])(?:exec|execSync|spawnSync)\s*\(\s*`ps\s+[^`$]*(?:-p|--pid)\s+\$\{(?:process\.pid|-?\d+)\}[^`$]*`([^;)]*)\)/.exec(
      line,
    );
  if (psMatch && isSafeCallTail(psMatch[1])) {
    return 'ps';
  }

  return null;
}

/**
 * In PHP, backticks `` `...` `` outside strings are the execution operator (shell_exec).
 * Inside single or double quotes, backticks are literal characters, commonly used
 * for MySQL identifier quoting (e.g. `DB::raw("`{$col}` + 1")`,
 * `"UPDATE \`media\` SET ... WHERE \`id\` IN ({$ids})"`).
 *
 * This function tracks quote and comment state from the start of the file to determine
 * whether a backtick at (targetLine, targetCol) is inside a string literal.
 */
function isPhpBacktickInString(content: string, targetLine: number, targetCol: number): boolean {
  let line = 0;
  let targetOffset = -1;
  let lineStart = 0;
  for (let i = 0; i < content.length; i++) {
    if (line === targetLine) {
      targetOffset = lineStart + targetCol;
      break;
    }
    if (content[i] === '\n') {
      line++;
      lineStart = i + 1;
    }
  }
  if (targetOffset === -1 && line === targetLine) {
    targetOffset = lineStart + targetCol;
  }
  if (targetOffset < 0 || targetOffset >= content.length) {
    return false;
  }

  let inString: "'" | '"' | null = null;
  let inBacktick = false;
  let inLineComment = false;
  let inBlockComment = false;

  for (let i = 0; i < targetOffset; i++) {
    const ch = content[i];
    const next = content[i + 1];

    if (inLineComment) {
      if (ch === '\n') {
        inLineComment = false;
      }
      continue;
    }

    if (inBlockComment) {
      if (ch === '*' && next === '/') {
        inBlockComment = false;
        i++;
      }
      continue;
    }

    if (inString !== null) {
      if (ch === '\\') {
        i++;
        continue;
      }
      if (ch === inString) {
        inString = null;
      }
      continue;
    }

    if (inBacktick) {
      if (ch === '\\') {
        i++;
        continue;
      }
      if (ch === '`') {
        inBacktick = false;
      }
      continue;
    }

    if (ch === '/' && next === '/') {
      inLineComment = true;
      i++;
      continue;
    }
    if (ch === '#') {
      inLineComment = true;
      continue;
    }
    if (ch === '/' && next === '*') {
      inBlockComment = true;
      i++;
      continue;
    }
    if (ch === "'" || ch === '"') {
      inString = ch;
      continue;
    }
    if (ch === '`') {
      inBacktick = true;
      continue;
    }
  }

  return inString !== null;
}

/**
 * Lower severity by one step.
 */
function downgradeSeverity(s: Severity): Severity {
  if (s === 'critical') return 'high';
  if (s === 'high') return 'medium';
  if (s === 'medium') return 'low';
  return 'low';
}

// ---------------------------------------------------------------------------
// Pre-compute a lookup map for O(1) rule selection
// ---------------------------------------------------------------------------

const RULE_BY_KEY = new Map<string, SecurityRule[]>();
for (const rule of RULES) {
  const arr = RULE_BY_KEY.get(rule.key) ?? [];
  arr.push(rule);
  RULE_BY_KEY.set(rule.key, arr);
}

// ---------------------------------------------------------------------------
// Scanner
// ---------------------------------------------------------------------------

const BATCH_SIZE = 100;
const MAX_FILE_SIZE = 512 * 1024; // 512 KB — skip larger files

function resolveRules(ruleNames: RuleName[]): SecurityRule[] {
  if (ruleNames.includes('all')) return RULES;
  const result: SecurityRule[] = [];
  const seen = new Set<string>();
  for (const name of ruleNames) {
    const rules = RULE_BY_KEY.get(name);
    if (rules) {
      for (const r of rules) {
        if (!seen.has(r.id)) {
          seen.add(r.id);
          result.push(r);
        }
      }
    }
  }
  return result;
}

/**
 * Normalize caller-supplied rule names. `batch` dispatches handlers without
 * running the tool's zod schema, so `rules` can arrive undefined, a string, or
 * contain unknown names. Returns only the valid names (empty when nothing
 * usable was supplied); `scanSecurity` defaults an omitted list to `["all"]`
 * and keeps rejecting an explicit empty/invalid list (no `undefined.includes`
 * TypeError any more).
 */
export function normalizeSecurityRules(input: unknown): RuleName[] {
  const raw = Array.isArray(input) ? input : typeof input === 'string' ? input.split(/[,\s]+/) : [];
  const valid: RuleName[] = [];
  for (const item of raw) {
    if (typeof item !== 'string') continue;
    const name = item.trim() as RuleName;
    if (name === 'all' || RULE_BY_KEY.has(name)) valid.push(name);
  }
  return valid;
}

function severityRank(s: Severity): number {
  return s === 'critical' ? 4 : s === 'high' ? 3 : s === 'medium' ? 2 : 1;
}

/**
 * Scan indexed files for security vulnerabilities using pattern matching.
 * Reads files in batches from disk (no N+1). Skips test files and files
 * above MAX_FILE_SIZE.
 */
export function scanSecurity(
  store: Store,
  projectRoot: string,
  opts: {
    scope?: string;
    rules?: RuleName[];
    severityThreshold?: Severity;
    /** Report findings whose confidence is "low" (default: false). */
    includeLowConfidence?: boolean;
    /** Restrict the scan to these exact project-relative file paths. */
    filePaths?: string[];
  },
): TraceMcpResult<SecurityScanResult> {
  // `rules` omitted → full scan; an explicit empty/invalid list is a caller
  // error (existing contract). batch bypasses zod, so normalize here.
  const activeRules = resolveRules(
    opts.rules === undefined ? ['all'] : normalizeSecurityRules(opts.rules),
  );
  if (activeRules.length === 0) {
    return err(validationError('No valid rules specified'));
  }

  const thresholdRank = severityRank(opts.severityThreshold ?? 'low');

  // Fetch file list from DB (already indexed)
  const scope = opts.scope?.replace(/\/+$/, '');
  const files: { path: string; language: string }[] = scope
    ? (store.db
        .prepare(
          "SELECT path, language FROM files WHERE path LIKE ? AND (status = 'ok' OR status IS NULL)",
        )
        .all(`${scope}%`) as { path: string; language: string }[])
    : (store.db
        .prepare("SELECT path, language FROM files WHERE status = 'ok' OR status IS NULL")
        .all() as { path: string; language: string }[]);

  // Optional exact-file restriction (path/file/files arguments, or the empty
  // list from a `scope:"changed"` scan with no git changes). Normalize
  // separators + `./` so `app\x.php`, `./app/x.php` and `app/x.php` agree.
  // An EXPLICIT empty array means "restrict to no files" — it must scan
  // nothing rather than silently fall back to the whole project; only an
  // omitted `filePaths` lifts the restriction.
  const onlyFiles =
    opts.filePaths !== undefined
      ? new Set(
          opts.filePaths.map((p) =>
            path
              .relative(projectRoot, path.isAbsolute(p) ? p : path.resolve(projectRoot, p))
              .split(path.sep)
              .join('/')
              .replace(/^\.\//, ''),
          ),
        )
      : null;

  const findings: SecurityFinding[] = [];
  let scanned = 0;

  // Process in batches
  for (let i = 0; i < files.length; i += BATCH_SIZE) {
    const batch = files.slice(i, i + BATCH_SIZE);

    for (const file of batch) {
      if (onlyFiles && !onlyFiles.has(file.path)) continue;
      // Skip test files
      if (/\.(?:test|spec)\.|__tests__|\/tests?\//i.test(file.path)) continue;

      const absPath = path.resolve(projectRoot, file.path);
      let content: string;
      try {
        const buf = readFileSync(absPath);
        if (buf.length > MAX_FILE_SIZE) continue;
        content = buf.toString('utf-8');
      } catch {
        continue; // File deleted since indexing, or unreadable
      }

      scanned++;
      const rawLines = content.split('\n');
      // Strip comments for languages where stripping is safe (C-style: //, /* */).
      // We keep the original raw lines for snippet display, but run pattern
      // matching against the stripped variant so JSDoc examples and `//` notes
      // never trigger a finding.
      const stripped =
        file.language === 'typescript' ||
        file.language === 'javascript' ||
        file.language === 'java' ||
        file.language === 'kotlin' ||
        file.language === 'scala' ||
        file.language === 'csharp' ||
        file.language === 'go' ||
        file.language === 'rust' ||
        file.language === 'swift' ||
        file.language === 'php'
          ? stripCommentsKeepStrings(content)
          : content;
      const lines = stripped.split('\n');

      for (const rule of activeRules) {
        if (severityRank(rule.severity) < thresholdRank) continue;

        for (const pattern of rule.patterns) {
          if (!pattern.languages.has(file.language)) continue;

          // Reset regex state for each file
          const re = new RegExp(pattern.regex.source, pattern.regex.flags);

          for (let lineIdx = 0; lineIdx < lines.length; lineIdx++) {
            const line = lines[lineIdx];
            // Skip lines blanked by comment stripping (all-whitespace).
            if (line.trim() === '') continue;
            re.lastIndex = 0;
            let match = re.exec(line);
            if (!match) continue;

            if (
              rule.key === 'command_injection' &&
              file.language === 'php' &&
              pattern.regex.source.includes('`')
            ) {
              while (match && isPhpBacktickInString(content, lineIdx, match.index)) {
                match = re.exec(line);
              }
              if (!match) continue;
            }

            const snippet = (rawLines[lineIdx] ?? line).trim();

            // Check false positive filters on the line + surrounding context
            const contextWindow = lines
              .slice(Math.max(0, lineIdx - 2), Math.min(lines.length, lineIdx + 3))
              .join('\n');

            let isFalsePositive = false;
            for (const fp of rule.falsePositiveFilters) {
              if (fp.test(contextWindow) || fp.test(file.path)) {
                isFalsePositive = true;
                break;
              }
            }
            if (!isFalsePositive && rule.key === 'command_injection' && file.language === 'php') {
              const phpVarMatch =
                /(?:exec|system|passthru|shell_exec|popen|proc_open)\s*\(\s*(\$[a-zA-Z_]\w*)/.exec(
                  line,
                );
              if (phpVarMatch && hasPhpEscapedShellAssignment(lines, lineIdx, phpVarMatch[1])) {
                isFalsePositive = true;
              }
            }
            if (isFalsePositive) continue;

            // Light reaching-defs: for rules driven by template interpolation
            // (command_injection, ssrf, and SQL via template literals / f-strings), DROP
            // the finding when every interpolation resolves to a literal const
            // binding in the same file.
            let interpolationSource: 'non_constant' | undefined;
            const isPyFString = file.language === 'python' && /f["']/.test(line);
            const usesTemplate = /\$\{/.test(line) || isPyFString;

            // Backward guard scan: drop when every interpolated value is
            // validated by an assertion or an early-exit check above the sink.
            if (
              usesTemplate &&
              (rule.key === 'sql_injection' ||
                rule.key === 'path_traversal' ||
                rule.key === 'command_injection' ||
                rule.key === 'ssrf')
            ) {
              const exprs = isPyFString
                ? extractPythonFStringExprs(line)
                : extractInterpolatedExprs(line);
              if (exprs.length > 0 && exprs.every((e) => hasGuardAbove(lines, lineIdx, e))) {
                continue;
              }
            }

            if (
              usesTemplate &&
              (rule.key === 'command_injection' ||
                rule.key === 'sql_injection' ||
                rule.key === 'ssrf')
            ) {
              const cls = isPyFString
                ? classifyPythonInterpolation(line, lines, lineIdx)
                : classifyInterpolation(line, lines, lineIdx);
              if (cls === 'constant') continue;
              interpolationSource = 'non_constant';
            }

            // SSRF: drop findings whose resolved URL host is on the safelist
            // (localhost, well-known SDK bases like api.anthropic.com).
            if (rule.key === 'ssrf' && usesTemplate) {
              const resolved = buildResolvedUrl(line, lines, lineIdx);
              if (resolved) {
                const host = extractHostFromUrl(resolved);
                if (host && SSRF_HOST_SAFELIST.has(host)) continue;
                // If we partially resolved a host literal directly in the template
                // (e.g. `http://127.0.0.1:${port}/...`), also drop on host hit.
              }
              // Fallback: look for a literal host substring directly in the line.
              const hostMatch = /https?:\/\/([A-Za-z0-9_.-]+)/i.exec(line);
              if (hostMatch) {
                const host = hostMatch[1].toLowerCase();
                if (SSRF_HOST_SAFELIST.has(host)) continue;
              }
            }

            // command_injection: if the command name is a literal (no $ on the
            // shell-command position) and only safe constants are interpolated,
            // already dropped above. Additionally drop when the only `${...}`
            // pieces are bound to a hardcoded allowlist array literal nearby —
            // we approximate by requiring constant resolution which is handled.

            // insecure_crypto (SHA-1/MD5): require a security-adjacent context.
            let evidence: string | undefined;
            if (rule.key === 'insecure_crypto' && /sha1?|md5/i.test(line)) {
              const ctx = isWeakHashSecurityContext(file.path, contextWindow);
              if (!ctx.ok) continue;
              evidence = ctx.evidence;
            }

            // ---- Per-rule safe-shape classification ----
            // Default confidence; we may downgrade severity and/or confidence
            // when a known-safe shape is recognized.
            let severity: Severity = rule.severity;
            let confidence: 'low' | 'medium' | 'high' = 'high';
            let fixOverride: string | null = null;

            if (rule.key === 'xss' && /\.innerHTML\s*=/.test(line)) {
              const cls = classifyInnerHtmlAssignment(line, lines, lineIdx);
              if (cls.safe) continue;
            }

            // SQL: value comes from a loop over a locally derived array or a qualified_table helper with parameterized query
            if (rule.key === 'sql_injection' && usesTemplate) {
              const exprs = isPyFString
                ? extractPythonFStringExprs(line)
                : extractInterpolatedExprs(line);
              if (exprs.length > 0 && exprs.every((e) => isLocalLoopVariable(lines, lineIdx, e))) {
                confidence = 'low';
                evidence = evidence ?? 'value iterated from a locally derived array';
              } else if (
                exprs.length > 0 &&
                /\$\d+|\?/.test(line) &&
                exprs.every(
                  (e) =>
                    isCompileTimeConstant(e, lines, lineIdx) ||
                    isQualifiedTableBinding(lines, e, lineIdx),
                )
              ) {
                confidence = 'low';
                evidence =
                  evidence ??
                  'table identifier resolved via qualified_table helper with parameterized query';
              }
            }

            if (rule.key === 'path_traversal' && /path\.(?:join|resolve)/.test(line)) {
              const cls = classifyPathResolve(line);
              if (cls.drop) continue;
              if (cls.downgrade) {
                severity = 'low';
                confidence = 'low';
                evidence = evidence ?? 'path.resolve anchored to known root directory';
              }
            }

            if (
              rule.key === 'path_traversal' &&
              file.language === 'python' &&
              isPythonProcSelfPidOpen(extractCallText(line, match.index), lines)
            ) {
              severity = 'low';
              confidence = 'low';
              evidence =
                evidence ?? 'path built from os.getpid()/os.getppid(), not attacker-controlled';
            }

            if (rule.key === 'ssrf' && usesTemplate) {
              const cls = classifySsrfTemplate(line, lines, lineIdx);
              if (cls === 'local' || cls === 'fixed_authority') continue;
              if (cls === 'config') {
                confidence = 'low';
                evidence = evidence ?? 'request URL built from operator configuration';
              }
              if (cls === 'downgrade') {
                severity = downgradeSeverity(severity); // high -> medium
                confidence = 'low';
                evidence = evidence ?? 'fetch base bound to a localhost-shaped identifier';
              }
            }

            if (rule.key === 'command_injection' && pattern.regex.source.includes('`')) {
              const cmdShape = classifyCommandInjection(line);
              if (cmdShape === 'open') {
                // GUI file-open verb with a path our process produced.
                severity = 'medium';
                confidence = 'medium';
                fixOverride =
                  'GUI file-open with a path our process produced; ensure the path is not attacker-controlled.';
              } else if (cmdShape === 'which') {
                severity = 'low';
                confidence = 'low';
                fixOverride =
                  '`which X` only looks up a binary by name and does not execute it; prefer a hardcoded allowlist of valid command names.';
              } else if (cmdShape === 'taskkill') {
                severity = 'low';
                confidence = 'low';
                fixOverride =
                  '`taskkill /PID X` argument bound to a known numeric PID; verify the source of the PID.';
              } else if (cmdShape === 'ps') {
                severity = 'low';
                confidence = 'low';
                fixOverride =
                  '`ps -p X` argument bound to a known numeric PID; verify the source of the PID.';
              }
            }

            if (rule.key === 'command_injection' && file.language === 'php') {
              fixOverride =
                'Escape shell arguments with escapeshellarg()/escapeshellcmd(), or avoid the shell entirely.';
            }

            // Apply confidence policy: critical/high require medium+ confidence.
            // Otherwise drop one severity step and tag evidence as "weak".
            if ((severity === 'critical' || severity === 'high') && confidence === 'low') {
              severity = downgradeSeverity(severity);
              evidence = evidence ?? 'weak';
            }

            // Honor the per-call severity threshold AFTER downgrades.
            if (severityRank(severity) < thresholdRank) continue;

            const finding: SecurityFinding = {
              rule_id: rule.id,
              rule_name: rule.name,
              severity,
              file: file.path,
              line: lineIdx + 1,
              column: match.index + 1,
              snippet: snippet.length > 200 ? `${snippet.slice(0, 200)}...` : snippet,
              fix: fixOverride ?? rule.fix,
              confidence,
            };
            if (interpolationSource) finding.interpolation_source = interpolationSource;
            if (evidence) finding.evidence = evidence;
            findings.push(finding);
          }
        }
      }
    }
  }

  // Low-confidence findings are weakly grounded by construction. Reporting them
  // by default is what trains users to ignore the whole list, so they are opt-in
  // and the suppressed count is surfaced instead of being silently dropped.
  let suppressedLow = 0;
  let reported = findings;
  if (!opts.includeLowConfidence) {
    reported = findings.filter((f) => f.confidence !== 'low');
    suppressedLow = findings.length - reported.length;
  }

  // Sort: critical first, then high, medium, low
  reported.sort((a, b) => severityRank(b.severity) - severityRank(a.severity));

  const summary: Record<Severity, number> = { critical: 0, high: 0, medium: 0, low: 0 };
  for (const f of reported) {
    summary[f.severity]++;
  }

  return ok({
    files_scanned: scanned,
    findings: reported,
    summary,
    suppressed_low_confidence: suppressedLow,
  });
}
