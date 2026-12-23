/**
 * Strict JSON parser that rejects duplicate object keys.
 *
 * `JSON.parse` silently keeps the last value for a repeated key, which means a
 * profile like `{"files":["a.ts"],"files":["b.ts"]}` validates against one
 * file set while a reviewer reads another. Profiles are an allowlist, so a
 * silent override is a security-relevant ambiguity, not a convenience.
 *
 * The parser is a small recursive-descent implementation over the JSON
 * grammar (RFC 8259). It tracks the keys already seen for every object at
 * every nesting depth, reports the line/column of the first duplicate, and
 * otherwise returns the same value `JSON.parse` would. It only runs on
 * profile-sized inputs (≤64 KiB) and is deterministic.
 */

export type StrictJsonErrorKind = 'invalid' | 'duplicate' | 'too_deep';

export class StrictJsonError extends Error {
  readonly kind: StrictJsonErrorKind;
  readonly key?: string;
  readonly line?: number;
  readonly column?: number;

  constructor(
    kind: StrictJsonErrorKind,
    message: string,
    details: { key?: string; line?: number; column?: number } = {},
  ) {
    super(message);
    this.name = 'StrictJsonError';
    this.kind = kind;
    if (details.key !== undefined) this.key = details.key;
    if (details.line !== undefined) this.line = details.line;
    if (details.column !== undefined) this.column = details.column;
  }
}

function locate(text: string, index: number): { line: number; column: number } {
  const before = text.slice(0, index);
  const lastNewline = before.lastIndexOf('\n');
  const line = before.split('\n').length;
  const column = index - lastNewline;
  return { line, column };
}

const NUMBER_RE = /-?(?:0|[1-9]\d*)(?:\.\d+)?(?:[eE][+-]?\d+)?/y;

export interface ParseStrictJsonOptions {
  /** Nesting depth ceiling; guards against pathological input. Default 64. */
  maxDepth?: number;
}

export function parseStrictJson(text: string, opts: ParseStrictJsonOptions = {}): unknown {
  const maxDepth = opts.maxDepth ?? 64;
  const len = text.length;
  let pos = 0;

  const fail = (message: string, at: number = pos): never => {
    const { line, column } = locate(text, at);
    throw new StrictJsonError(
      'invalid',
      `Invalid JSON at line ${line}, column ${column}: ${message}`,
      { line, column },
    );
  };

  const skipWs = (): void => {
    while (pos < len) {
      const c = text.charCodeAt(pos);
      if (c === 0x20 || c === 0x0a || c === 0x0d || c === 0x09) pos++;
      else break;
    }
  };

  const parseString = (): string => {
    if (text[pos] !== '"') fail('expected a string');
    const start = pos;
    pos++;
    while (pos < len) {
      const ch = text[pos];
      if (ch === '"') {
        pos++;
        const raw = text.slice(start, pos);
        try {
          return JSON.parse(raw) as string;
        } catch {
          return fail('invalid string escape sequence', start);
        }
      }
      if (ch === '\\') {
        // Skip the escaped character (or `u` + the hex digits, which contain
        // no quotes); JSON.parse validates the escape itself once the closing
        // quote is found.
        pos += 2;
        continue;
      }
      const code = text.charCodeAt(pos);
      if (code < 0x20) return fail('unescaped control character in string');
      pos++;
    }
    return fail('unterminated string', start);
  };

  const parseNumber = (): number => {
    NUMBER_RE.lastIndex = pos;
    const match = NUMBER_RE.exec(text);
    if (!match || match.index !== pos || match[0].length === 0) {
      return fail('invalid number');
    }
    pos += match[0].length;
    return Number(match[0]);
  };

  const parseLiteral = (word: 'true' | 'false' | 'null'): boolean | null => {
    if (!text.startsWith(word, pos)) return fail(`unexpected token, expected ${word}`);
    pos += word.length;
    if (word === 'true') return true;
    if (word === 'false') return false;
    return null;
  };

  const parseObject = (depth: number): Record<string, unknown> => {
    pos++; // {
    const out: Record<string, unknown> = {};
    const keys = new Set<string>();
    skipWs();
    if (text[pos] === '}') {
      pos++;
      return out;
    }
    for (;;) {
      skipWs();
      if (pos >= len) fail('unterminated object');
      if (text[pos] !== '"') fail('expected an object key string');
      const keyStart = pos;
      const key = parseString();
      if (keys.has(key)) {
        const { line, column } = locate(text, keyStart);
        throw new StrictJsonError(
          'duplicate',
          `Duplicate JSON key "${key}" at line ${line}, column ${column}`,
          { key, line, column },
        );
      }
      keys.add(key);
      skipWs();
      if (text[pos] !== ':') fail('expected ":" after object key');
      pos++;
      skipWs();
      const value = parseValue(depth + 1);
      // defineProperty (not assignment) so a `__proto__` key stays an own
      // data property, exactly like JSON.parse — never a prototype write.
      Object.defineProperty(out, key, {
        value,
        enumerable: true,
        writable: true,
        configurable: true,
      });
      skipWs();
      const next = text[pos];
      if (next === ',') {
        pos++;
        continue;
      }
      if (next === '}') {
        pos++;
        return out;
      }
      fail('expected "," or "}" in object');
    }
  };

  const parseArray = (depth: number): unknown[] => {
    pos++; // [
    const out: unknown[] = [];
    skipWs();
    if (text[pos] === ']') {
      pos++;
      return out;
    }
    for (;;) {
      skipWs();
      out.push(parseValue(depth + 1));
      skipWs();
      const next = text[pos];
      if (next === ',') {
        pos++;
        continue;
      }
      if (next === ']') {
        pos++;
        return out;
      }
      fail('expected "," or "]" in array');
    }
  };

  const parseValue = (depth: number): unknown => {
    if (depth > maxDepth) {
      const { line, column } = locate(text, pos);
      throw new StrictJsonError(
        'too_deep',
        `Invalid JSON at line ${line}, column ${column}: nesting exceeds ${maxDepth} levels`,
        { line, column },
      );
    }
    skipWs();
    if (pos >= len) fail('unexpected end of JSON');
    const ch = text[pos];
    if (ch === '{') return parseObject(depth);
    if (ch === '[') return parseArray(depth);
    if (ch === '"') return parseString();
    if (ch === 't') return parseLiteral('true');
    if (ch === 'f') return parseLiteral('false');
    if (ch === 'n') return parseLiteral('null');
    if (ch === '-' || (ch >= '0' && ch <= '9')) return parseNumber();
    return fail(`unexpected character "${ch}"`);
  };

  skipWs();
  if (pos >= len) fail('empty input');
  const value = parseValue(0);
  skipWs();
  if (pos < len) fail('unexpected trailing content');
  return value;
}
