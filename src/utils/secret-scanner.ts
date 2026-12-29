/**
 * Content-based secret scanner for model-bound task packs and persisted
 * verification logs.
 *
 * Pattern set follows request-env's secret.rs: well-known key prefixes, PEM
 * private keys, JWTs, credentials embedded in URLs, and password/secret/token
 * assignments. Findings carry only kind, 1-based line and matched length — the
 * matched value is never returned, so compact errors and logs cannot echo the
 * secret they just flagged.
 *
 * This is a heuristic filter (placeholders like example/changeme/${VAR} are
 * ignored), not a guarantee that no secret ever slips through. Callers can
 * bypass or whitelist findings deliberately (e.g. oneshot --allow-secret).
 */

export type SecretKind =
  | 'pem'
  | 'anthropic-key'
  | 'sk-key'
  | 'github-token'
  | 'gitlab-token'
  | 'slack-token'
  | 'aws-key'
  | 'google-api-key'
  | 'telegram-bot-token'
  | 'jwt'
  | 'url-credentials'
  | 'assignment-secret';

export interface SecretFinding {
  kind: SecretKind;
  /** 1-based line number of the match. */
  line: number;
  /** Length of the matched secret value (never the value itself). */
  length: number;
}

interface SecretPattern {
  kind: SecretKind;
  regex: RegExp;
  /** Capture group holding only the secret value (defaults to the whole match). */
  valueGroup?: number;
  /** Bare env-style value: require a digit or a non-identifier symbol. */
  distinctiveValue?: boolean;
}

interface RangeMatch {
  kind: SecretKind;
  start: number;
  end: number;
  length: number;
}

// PEM blocks span lines, so they are matched before the per-line pass.
const PEM_BLOCK_RE =
  /-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----(?:[\s\S]*?-----END [A-Z0-9 ]*PRIVATE KEY-----|[\s\S]*$)/g;

// All regexes carry g (scan every match on a line) and d (indices, so
// redaction can replace only the secret value and keep the surrounding text).
const SECRET_PATTERNS: SecretPattern[] = [
  {
    kind: 'anthropic-key',
    regex: /\bsk-ant-[A-Za-z0-9_-]{16,}/dg,
  },
  {
    kind: 'sk-key',
    regex: /\bsk-(?!ant-)[A-Za-z0-9_-]{20,}/dg,
  },
  {
    kind: 'github-token',
    regex: /\b(?:ghp_|gho_|ghs_|ghu_|github_pat_)[A-Za-z0-9_]{20,}/dg,
  },
  {
    kind: 'gitlab-token',
    regex: /\bglpat-[A-Za-z0-9_-]{16,}/dg,
  },
  {
    kind: 'slack-token',
    regex: /\bxox[abprs]-[A-Za-z0-9-]{10,}/dg,
  },
  {
    kind: 'aws-key',
    regex: /\b(?:AKIA|ASIA)[0-9A-Z]{16}\b/dg,
  },
  {
    kind: 'google-api-key',
    regex: /\bAIza[0-9A-Za-z_-]{30,}/dg,
  },
  {
    kind: 'telegram-bot-token',
    regex: /\b\d{8,10}:[A-Za-z0-9_-]{35}\b/dg,
  },
  {
    kind: 'jwt',
    regex: /\beyJ[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}\.[A-Za-z0-9_-]{8,}/dg,
  },
  {
    kind: 'url-credentials',
    regex: /\b[a-zA-Z][a-zA-Z0-9+.-]*:\/\/[^/\s:@]+:([^/\s@]+)@/dg,
    valueGroup: 1,
  },
  {
    kind: 'assignment-secret',
    regex:
      /(?<![A-Za-z0-9])(?:password|passwd|pwd|secret[_-]?key|secret|token|api[_-]?key|access[_-]?key|private[_-]?key|client[_-]?secret|auth[_-]?token)(?![A-Za-z0-9])['"]?\s*[:=]\s*(['"`])([^'"`\n]{8,})\1/dgi,
    valueGroup: 2,
  },
  {
    // Bare config/.env assignments anchored at the line start: catches
    // prefixed names (DB_PASSWORD=, MY_API_KEY=) and unquoted values without
    // matching code such as `const apiKey = process.env...`. Uppercase-only
    // keeps lowercase code assignments out of this branch; dots/parens/
    // brackets/braces/commas/$ are excluded so lookups like
    // `API_KEY: process.env.API_KEY` never capture a value.
    kind: 'assignment-secret',
    regex:
      /^[ \t]*(?:export[ \t]+)?(?:[A-Z0-9]+[_.-])*(?:PASSWORD|PASSWD|PWD|SECRET[_-]?KEY|SECRET|TOKEN|API[_-]?KEY|ACCESS[_-]?KEY|PRIVATE[_-]?KEY|CLIENT[_-]?SECRET|AUTH[_-]?TOKEN)(?:[_.-][A-Z0-9]+)*[ \t]*[:=][ \t]*([^\s'"`.,()[\]{}$]{8,})/dg,
    valueGroup: 1,
    distinctiveValue: true,
  },
];

const PLACEHOLDER_WORDS = [
  'example',
  'changeme',
  'change-me',
  'change_me',
  'placeholder',
  'dummy',
  'fake',
  'redacted',
  'sample',
  'xxxx',
  'replace',
  'your_',
  'your-',
  'test-',
  'test_',
];

const PLACEHOLDER_EXACT = new Set([
  'password',
  'passwd',
  'pass',
  'secret',
  'token',
  'apikey',
  'api_key',
  'key',
  'none',
  'null',
  'undefined',
  'value',
]);

/** Environment variable names matching this rule are withheld from checks. */
const SENSITIVE_ENV_NAME_RE = /TOKEN|SECRET|PASSWORD|API_KEY|CREDENTIAL/i;

/** True when an env var name looks like it carries a credential. */
export function isSensitiveEnvName(name: string): boolean {
  return SENSITIVE_ENV_NAME_RE.test(name);
}

function isMeaningfulValue(value: string): boolean {
  const v = value.trim();
  if (v.length < 6) return false;
  if (v.includes('<') || v.includes('>') || v.includes('${') || v.includes('{{')) return false;
  const lower = v.toLowerCase();
  if (PLACEHOLDER_WORDS.some((word) => lower.includes(word))) return false;
  if (PLACEHOLDER_EXACT.has(lower)) return false;
  if (/^(.)\1+$/.test(v)) return false;
  return true;
}

function charClassCount(value: string): number {
  let count = 0;
  if (/[a-z]/.test(value)) count += 1;
  if (/[A-Z]/.test(value)) count += 1;
  if (/[0-9]/.test(value)) count += 1;
  if (/[^A-Za-z0-9]/.test(value)) count += 1;
  return count;
}

function isMeaningfulMatch(def: SecretPattern, value: string): boolean {
  if (!isMeaningfulValue(value)) return false;
  if (def.kind === 'assignment-secret') {
    // Long enough with 2 character classes, or slightly shorter when the
    // value mixes 3+ classes (e.g. S3cr3tPassw0rd!).
    const classes = charClassCount(value);
    if (!((value.length >= 16 && classes >= 2) || (value.length >= 12 && classes >= 3))) {
      return false;
    }
    if (def.distinctiveValue && !/[0-9]|[^A-Za-z0-9_-]/.test(value)) return false;
    return true;
  }
  if (def.kind === 'url-credentials') return value.length >= 4;
  return true;
}

function isMeaningfulPem(block: string): boolean {
  const body = block
    .split(/\r?\n/)
    .filter(
      (line) =>
        !/^-----BEGIN [A-Z0-9 ]*PRIVATE KEY-----$/.test(line.trim()) &&
        !/^-----END [A-Z0-9 ]*PRIVATE KEY-----$/.test(line.trim()),
    )
    .join('')
    .replace(/\s+/g, '');
  // A bare header in clipped content is still suspicious; ignore only bodies
  // that are obviously placeholders or not PEM-like.
  if (body.length === 0) return isMeaningfulValue('BEGIN PRIVATE KEY');
  if (body.length < 16) return false;
  if (!/^[A-Za-z0-9+/=_-]+$/.test(body)) return false;
  return isMeaningfulValue(body);
}

function pickValue(def: SecretPattern, match: RegExpExecArray): RangeMatch | null {
  const group = def.valueGroup ?? 0;
  const value = match[group];
  if (value === undefined || !isMeaningfulMatch(def, value)) return null;
  const indices = match.indices?.[group];
  if (!indices) return null;
  return { kind: def.kind, start: indices[0], end: indices[1], length: value.length };
}

function collectLineMatches(line: string): RangeMatch[] {
  const found: RangeMatch[] = [];
  for (const def of SECRET_PATTERNS) {
    const re = def.regex;
    re.lastIndex = 0;
    let match: RegExpExecArray | null;
    while ((match = re.exec(line)) !== null) {
      if (match[0].length === 0) {
        re.lastIndex += 1;
        continue;
      }
      const picked = pickValue(def, match);
      if (!picked) continue;
      if (found.some((existing) => picked.start < existing.end && picked.end > existing.start)) {
        continue;
      }
      found.push(picked);
    }
  }
  return found.sort((a, b) => a.start - b.start);
}

function lineNumberAt(text: string, index: number): number {
  let line = 1;
  for (let i = 0; i < index && i < text.length; i++) {
    if (text.charCodeAt(i) === 10) line += 1;
  }
  return line;
}

/** Scan text for secret-like content; returns metadata only, never values. */
export function scanSecrets(text: string): SecretFinding[] {
  if (typeof text !== 'string' || text.length === 0) return [];
  const findings: SecretFinding[] = [];
  const coveredLines = new Set<number>();

  const pemRe = new RegExp(PEM_BLOCK_RE.source, PEM_BLOCK_RE.flags);
  let pemMatch: RegExpExecArray | null;
  while ((pemMatch = pemRe.exec(text)) !== null) {
    if (pemMatch[0].length === 0) {
      pemRe.lastIndex += 1;
      continue;
    }
    if (!isMeaningfulPem(pemMatch[0])) continue;
    const startLine = lineNumberAt(text, pemMatch.index);
    const span = (pemMatch[0].match(/\n/g) ?? []).length;
    findings.push({ kind: 'pem', line: startLine, length: pemMatch[0].length });
    for (let lineNo = startLine; lineNo <= startLine + span; lineNo++) {
      coveredLines.add(lineNo);
    }
  }

  const lines = text.split(/\r?\n/);
  for (let i = 0; i < lines.length; i++) {
    const lineNo = i + 1;
    if (coveredLines.has(lineNo)) continue;
    for (const match of collectLineMatches(lines[i])) {
      findings.push({ kind: match.kind, line: lineNo, length: match.length });
    }
  }
  return findings.sort((a, b) => a.line - b.line);
}

/** Replace secret-like matches with `<redacted:kind>`; keeps surrounding text. */
export function redactSecrets(text: string): string {
  if (typeof text !== 'string' || text.length === 0) return text;
  let out = text.replace(new RegExp(PEM_BLOCK_RE.source, PEM_BLOCK_RE.flags), (block) =>
    isMeaningfulPem(block) ? '<redacted:pem>' : block,
  );
  out = out
    .split('\n')
    .map((line) => {
      const matches = collectLineMatches(line);
      if (matches.length === 0) return line;
      let result = '';
      let cursor = 0;
      for (const match of matches) {
        result += line.slice(cursor, match.start) + `<redacted:${match.kind}>`;
        cursor = match.end;
      }
      return result + line.slice(cursor);
    })
    .join('\n');
  return out;
}
