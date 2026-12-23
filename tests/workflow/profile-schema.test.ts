import { describe, expect, it } from 'vitest';
import { parseStrictJson, StrictJsonError } from '../../src/workflow/strict-json.js';
import { checkProfilePath, isStrictlyInside } from '../../src/workflow/path-safety.js';
import {
  collectFrozenPaths,
  createWorkProfile,
  parseWorkProfile,
  parseWorkProfileDetailed,
  validateProfileSemantics,
  WORK_PROFILE_MAX_BYTES,
  type WorkProfile,
} from '../../src/workflow/profile-schema.js';
import {
  formatProfileIssues,
  WorkProfileValidationError,
  type WorkProfileIssueCode,
} from '../../src/workflow/errors.js';
import { expectProfileError, shopProfile } from './helpers.js';

function issueCodesOf(profile: WorkProfile): WorkProfileIssueCode[] {
  return validateProfileSemantics(profile).map((issue) => issue.code);
}

function semIssues(profile: WorkProfile) {
  return validateProfileSemantics(profile);
}

const EXPECTED_FROZEN = [{ path: 'check.mjs', check: 'units' }];

describe('strict JSON parser', () => {
  it('parses the JSON grammar and preserves escapes and numbers', () => {
    const value = parseStrictJson(
      '{"a": "line\\nquote\\"\\u00e9", "b": [true, false, null, -1.5e2, 0]}',
    );
    expect(value).toEqual({ a: 'line\nquote"é', b: [true, false, null, -150, 0] });
  });

  it('rejects duplicate object keys at the top level with line and column', () => {
    let error: unknown;
    try {
      parseStrictJson('{\n  "files": ["a"],\n  "files": ["b"]\n}');
    } catch (err) {
      error = err;
    }
    expect(error).toBeInstanceOf(StrictJsonError);
    const strict = error as StrictJsonError;
    expect(strict.kind).toBe('duplicate');
    expect(strict.key).toBe('files');
    expect(strict.line).toBe(3);
    expect(strict.column).toBe(3);
    expect(strict.message).toContain('Duplicate JSON key "files"');
  });

  it('rejects duplicate keys at nested depth', () => {
    const error = (() => {
      try {
        parseStrictJson('{"checks":[{"name":"a","name":"b"}]}');
      } catch (err) {
        return err as StrictJsonError;
      }
      return null;
    })();
    expect(error?.kind).toBe('duplicate');
    expect(error?.key).toBe('name');
  });

  it('keeps __proto__ as an own data property (no prototype pollution)', () => {
    const value = parseStrictJson('{"__proto__": {"polluted": true}}') as Record<string, unknown>;
    expect(Object.getPrototypeOf(value)).toBe(Object.prototype);
    expect(Object.hasOwn(value, '__proto__')).toBe(true);
    expect(({} as Record<string, unknown>).polluted).toBeUndefined();
  });

  it.each([
    ['', 'empty input'],
    ['{"a": 1,}', 'expected an object key string'],
    ['{"a": 1} trailing', 'unexpected trailing content'],
    ['{"a": "unterminated', 'unterminated string'],
    ['[1, 2', 'expected "," or "]" in array'],
    ['{"a": 01}', 'expected "," or "}" in object'],
    ['tru', 'unexpected token'],
    ['{"a": }', 'unexpected character'],
  ])('reports invalid JSON %j', (text, fragment) => {
    let error: StrictJsonError | null = null;
    try {
      parseStrictJson(text);
    } catch (err) {
      error = err as StrictJsonError;
    }
    expect(error).toBeInstanceOf(StrictJsonError);
    expect(error?.kind).toBe('invalid');
    expect(error?.message).toContain(fragment);
    expect(error?.message).toMatch(/line \d+, column \d+/);
  });

  it('rejects nesting beyond maxDepth', () => {
    const deep = `${'['.repeat(70)}1${']'.repeat(70)}`;
    let error: StrictJsonError | null = null;
    try {
      parseStrictJson(deep);
    } catch (err) {
      error = err as StrictJsonError;
    }
    expect(error?.kind).toBe('too_deep');
    expect(error?.message).toContain('nesting exceeds 64 levels');
  });
});

describe('path safety', () => {
  it('accepts ordinary repo-relative paths with inner spaces and unicode', () => {
    expect(checkProfilePath('src/price.ts')).toEqual({ ok: true });
    expect(checkProfilePath('src/my module/цена.ts')).toEqual({ ok: true });
    expect(checkProfilePath('docs/a-b_c.d.ts')).toEqual({ ok: true });
  });

  it('allows hidden segments only when explicitly opted in', () => {
    const hidden = '.trace-mcp/work-profiles/shop.json';
    expect(checkProfilePath(hidden).ok).toBe(false);
    expect(checkProfilePath(hidden, { allowHiddenSegments: true })).toEqual({ ok: true });
    // `.git` stays forbidden even with hidden segments allowed.
    expect(checkProfilePath('.git/config', { allowHiddenSegments: true }).ok).toBe(false);
    expect(checkProfilePath('sub/.GIT/config', { allowHiddenSegments: true }).ok).toBe(false);
    // A leading space is rejected even when hidden segments are allowed.
    expect(
      checkProfilePath(' .trace-mcp/work-profiles/shop.json', { allowHiddenSegments: true }).ok,
    ).toBe(false);
    expect(
      checkProfilePath('.trace-mcp/ work-profiles/shop.json', { allowHiddenSegments: true }).ok,
    ).toBe(false);
  });

  it.each([
    ['', 'PATH', 'non-empty'],
    ['/etc/passwd', 'TRAVERSAL', 'absolute paths'],
    ['../secret.ts', 'TRAVERSAL', 'path traversal'],
    ['src/../secret.ts', 'TRAVERSAL', 'path traversal'],
    ['src/./a.ts', 'TRAVERSAL', 'path traversal'],
    ['~/secret.ts', 'TRAVERSAL', 'absolute paths'],
    ['C:/secret.ts', 'TRAVERSAL', 'absolute paths'],
    ['src\\a.ts', 'PATH', 'forward slashes'],
    ['src//a.ts', 'PATH', 'empty segment'],
    ['src/a.ts/', 'PATH', 'name a file, not a directory'],
    ['.git/config', 'PATH', '.git path segment'],
    ['.hidden/a.ts', 'PATH', 'hidden path segments'],
    ['src/a. /b.ts', 'PATH', 'must not start or end'],
    [' src/a.ts', 'PATH', 'must not start or end'],
    ['src/ a.ts', 'PATH', 'must not start or end'],
    ['src/a.ts ', 'PATH', 'must not start or end'],
    ['src/a\u2028b.ts', 'PATH', 'control characters'],
    ['src/a\u2029b.ts', 'PATH', 'control characters'],
    ['src/a\u0085b.ts', 'PATH', 'control characters'],
    ['src/con.ts', 'PATH', 'Windows device names'],
    ['src/NUL', 'PATH', 'Windows device names'],
    ['src/bad:name.ts', 'PATH', 'disallowed characters'],
    ['src/\u0000bad.ts', 'PATH', 'control characters'],
    [`src/${'a'.repeat(240)}.ts`, 'PATH', 'characters'],
  ])('rejects %j with %s (%s)', (path, code, fragment) => {
    const result = checkProfilePath(path);
    expect(result.ok).toBe(false);
    if (!result.ok) {
      expect(result.code).toBe(code);
      expect(result.message).toContain(fragment);
    }
  });

  it('isStrictlyInside excludes the root itself and parent paths', () => {
    expect(isStrictlyInside('/repo', '/repo/src/a.ts')).toBe(true);
    expect(isStrictlyInside('/repo', '/repo/..foo/a.ts')).toBe(true);
    expect(isStrictlyInside('/repo', '/repo')).toBe(false);
    expect(isStrictlyInside('/repo', '/repo-other/a.ts')).toBe(false);
    expect(isStrictlyInside('/repo', '/repo/../etc/passwd')).toBe(false);
    expect(isStrictlyInside('/repo', '/repo/..')).toBe(false);
  });
});

describe('profile schema parsing', () => {
  it('parses a valid profile', () => {
    const result = parseWorkProfileDetailed(JSON.stringify(shopProfile()));
    expect(result.ok).toBe(true);
    if (result.ok) {
      expect(result.profile.name).toBe('shop');
      expect(result.profile.version).toBe(1);
      expect(result.profile.files).toHaveLength(3);
    }
  });

  it('rejects duplicate JSON keys as DUPLICATE_KEY', () => {
    const text = `{"version":1,"name":"shop","files":["a.ts"],"files":["b.ts"],"create":[],"checks":[{"name":"c","argv":["node"],"timeoutMs":1000}],"purpose":"p"}`;
    const result = parseWorkProfileDetailed(text);
    expect(result.ok).toBe(false);
    if (!result.ok) {
      expect(result.issues[0]?.code).toBe('DUPLICATE_KEY');
      expect(result.issues[0]?.path).toBe('$');
      expect(result.issues[0]?.message).toContain('Duplicate JSON key "files"');
    }
  });

  it('rejects oversized payloads before parsing', () => {
    const result = parseWorkProfileDetailed(' '.repeat(WORK_PROFILE_MAX_BYTES + 1));
    expect(result.ok).toBe(false);
    if (!result.ok) {
      expect(result.issues[0]?.code).toBe('PROFILE_TOO_LARGE');
      expect(result.issues[0]?.message).toContain(`${WORK_PROFILE_MAX_BYTES}`);
    }
  });

  it('rejects unknown top-level and nested keys', () => {
    const withExtra = { ...shopProfile(), extra: true };
    const top = parseWorkProfileDetailed(JSON.stringify(withExtra));
    expect(top.ok).toBe(false);
    if (!top.ok) {
      expect(top.issues[0]?.code).toBe('SCHEMA');
      expect(top.issues[0]?.path).toBe('$');
      expect(top.issues[0]?.message).toBe('Unrecognized key(s): "extra"');
    }

    const nestedProfile = shopProfile();
    const nestedCheck = { ...nestedProfile.checks[0], sneaky: 1 };
    const nested = parseWorkProfileDetailed(
      JSON.stringify({ ...nestedProfile, checks: [nestedCheck] }),
    );
    expect(nested.ok).toBe(false);
    if (!nested.ok) {
      expect(nested.issues[0]?.path).toBe('checks.0');
      expect(nested.issues[0]?.message).toContain('Unrecognized key(s): "sneaky"');
    }
  });

  it.each([
    ['version', { version: 2 }, 'version'],
    ['name', { name: 'Shop' }, 'name'],
    ['name', { name: '1shop' }, 'name'],
    ['name', { name: '' }, 'name'],
    ['purpose', { purpose: '' }, 'purpose'],
    ['purpose', { purpose: 'x'.repeat(281) }, 'purpose'],
    ['files', { files: [] }, 'files'],
    ['files', { files: Array.from({ length: 65 }, (_, i) => `src/f${i}.ts`) }, 'files'],
    ['create', { create: Array.from({ length: 65 }, (_, i) => `src/n${i}.ts`) }, 'create'],
    ['checks', { checks: [] }, 'checks'],
    [
      'checks',
      {
        checks: Array.from({ length: 17 }, (_, i) => ({
          name: `c${i}`,
          argv: ['node'],
          timeoutMs: 1000,
        })),
      },
      'checks',
    ],
    [
      'check name',
      { checks: [{ name: 'Units', argv: ['node'], timeoutMs: 1000 }] },
      'checks.0.name',
    ],
    ['check argv empty', { checks: [{ name: 'c', argv: [], timeoutMs: 1000 }] }, 'checks.0.argv'],
    [
      'check argv too many',
      { checks: [{ name: 'c', argv: Array.from({ length: 65 }, () => 'a'), timeoutMs: 1000 }] },
      'checks.0.argv',
    ],
    [
      'check argv too long',
      { checks: [{ name: 'c', argv: ['a'.repeat(1001)], timeoutMs: 1000 }] },
      'checks.0.argv.0',
    ],
    [
      'timeoutMs below min',
      { checks: [{ name: 'c', argv: ['node'], timeoutMs: 999 }] },
      'checks.0.timeoutMs',
    ],
    [
      'timeoutMs above max',
      { checks: [{ name: 'c', argv: ['node'], timeoutMs: 1_800_001 }] },
      'checks.0.timeoutMs',
    ],
    [
      'timeoutMs non-integer',
      { checks: [{ name: 'c', argv: ['node'], timeoutMs: 1000.5 }] },
      'checks.0.timeoutMs',
    ],
    ['tools slot', { tools: { buidl: 'node' } }, 'tools'],
    ['tools id', { tools: { lsp: 'Bad Tool' } }, 'tools.lsp'],
  ])('rejects schema violation: %s', (_label, overrides, expectedPath) => {
    const result = parseWorkProfileDetailed(JSON.stringify({ ...shopProfile(), ...overrides }));
    expect(result.ok).toBe(false);
    if (!result.ok) {
      expect(result.issues.some((issue) => issue.path === expectedPath)).toBe(true);
      expect(result.issues.every((issue) => issue.code === 'SCHEMA')).toBe(true);
    }
  });

  it('parseWorkProfile throws a formatted WorkProfileValidationError', () => {
    const error = expectProfileError(() => parseWorkProfile('{"version": 2}'));
    expect(error.name).toBe('WorkProfileValidationError');
    expect(error.message).toContain('Invalid work profile');
    expect(formatProfileIssues(error.issues)).toContain(error.issues[0]?.message ?? '');
    expect(error.issues.some((issue) => issue.path === 'version')).toBe(true);
  });

  it('createWorkProfile fills version and keeps tools optional', () => {
    const withoutTools = createWorkProfile({
      name: 'a',
      purpose: 'p',
      files: ['a.ts'],
      create: [],
      checks: [{ name: 'c', argv: ['node'], timeoutMs: 1000 }],
    });
    expect(withoutTools.version).toBe(1);
    expect(withoutTools.tools).toBeUndefined();
    expect(parseWorkProfileDetailed(JSON.stringify(withoutTools)).ok).toBe(true);
  });
});

describe('profile semantic validation', () => {
  it('accepts the default shop profile and reports its frozen check path', () => {
    const profile = shopProfile();
    expect(semIssues(profile)).toEqual([]);
    expect(collectFrozenPaths(profile)).toEqual(EXPECTED_FROZEN);
  });

  it('reports blank and multi-line purpose with an actionable path', () => {
    const blank = semIssues(shopProfile({ purpose: '   ' }));
    expect(blank).toEqual([
      { code: 'PURPOSE', path: 'purpose', message: 'purpose must not be blank' },
    ]);

    const multi = semIssues(shopProfile({ purpose: 'one\ntwo' }));
    expect(multi[0]?.code).toBe('PURPOSE');
    expect(multi[0]?.message).toContain('single line');

    for (const separator of ['\u0085', '\u2028', '\u2029']) {
      const separated = semIssues(shopProfile({ purpose: `one${separator}two` }));
      expect(separated[0]?.code).toBe('PURPOSE');
      expect(separated[0]?.message).toContain('single line');
    }
  });

  it('rejects case-insensitive duplicate files and file/create collisions', () => {
    const dup = semIssues(shopProfile({ files: ['src/price.ts', 'src/Price.ts'], create: [] }));
    expect(dup.some((i) => i.code === 'CASE_DUPLICATE' && i.path === 'files.1')).toBe(true);
    expect(dup.find((i) => i.path === 'files.1')?.message).toContain('files.0');

    const collision = semIssues(shopProfile({ files: ['src/price.ts'], create: ['src/PRICE.ts'] }));
    const issue = collision.find((i) => i.path === 'create.0');
    expect(issue?.code).toBe('CASE_DUPLICATE');
    expect(issue?.message).toContain('collides with allowed file');

    const dupCreate = semIssues(
      shopProfile({ files: ['src/price.ts'], create: ['src/new.ts', 'src/NEW.ts'] }),
    );
    expect(dupCreate.some((i) => i.code === 'CASE_DUPLICATE' && i.path === 'create.1')).toBe(true);
  });

  it('rejects duplicate check names case-insensitively', () => {
    const profile = shopProfile({
      checks: [
        { name: 'units', slot: 'test', argv: ['node'], timeoutMs: 1000 },
        { name: 'UNITS', slot: 'test', argv: ['node'], timeoutMs: 1000 },
      ],
    });
    const issues = semIssues(profile);
    const dup = issues.find((i) => i.code === 'DUPLICATE_CHECK');
    expect(dup?.path).toBe('checks.1.name');
    expect(dup?.message).toContain('checks.0');
  });

  it.each([
    ['relative executable', ['./scripts/check.mjs'], 'checks.0.argv.0', 'bare executable name'],
    ['path executable', ['/usr/bin/node'], 'checks.0.argv.0', 'bare executable name'],
    ['control char', ['node', 'a\u0000b'], 'checks.0.argv.1', 'control characters'],
    ['next-line separator', ['node', 'a\u0085b'], 'checks.0.argv.1', 'control characters'],
    ['line separator', ['node', 'a\u2028b'], 'checks.0.argv.1', 'control characters'],
    ['paragraph separator', ['node', 'a\u2029b'], 'checks.0.argv.1', 'control characters'],
  ])('rejects unsafe argv: %s', (_label, argv, expectedPath, fragment) => {
    const profile = shopProfile({
      checks: [{ name: 'units', slot: 'test', argv, timeoutMs: 1000 }],
    });
    const issues = semIssues(profile);
    const issue = issues.find((i) => i.code === 'ARGV' && i.path === expectedPath);
    expect(issue?.message).toContain(fragment);
  });

  it('marks path-syntax failures with the path field location', () => {
    const profile = shopProfile({
      files: ['src/price.ts', '../outside.ts', '.hidden.ts'],
      create: ['/abs.ts', 'src//x.ts'],
    });
    const issues = semIssues(profile);
    expect(issues.find((i) => i.path === 'files.1')?.code).toBe('TRAVERSAL');
    expect(issues.find((i) => i.path === 'files.2')?.code).toBe('PATH');
    expect(issues.find((i) => i.path === 'create.0')?.code).toBe('TRAVERSAL');
    expect(issues.find((i) => i.path === 'create.1')?.code).toBe('PATH');
  });

  it('requires a matching check slot for every chosen tool slot except lsp', () => {
    const missing = semIssues(
      shopProfile({
        tools: { build: 'node', lint: 'biome' },
        checks: [{ name: 'units', slot: 'test', argv: ['node'], timeoutMs: 1000 }],
      }),
    );
    const paths = missing.filter((i) => i.code === 'TOOL_SLOT').map((i) => i.path);
    expect(paths).toEqual(['tools.build', 'tools.lint']);
    expect(missing.find((i) => i.path === 'tools.build')?.message).toContain('slot "build"');

    const lspOnly = semIssues(
      shopProfile({
        tools: { lsp: 'typescript' },
        checks: [{ name: 'units', argv: ['node'], timeoutMs: 1000 }],
      }),
    );
    expect(lspOnly).toEqual([]);

    const matching = semIssues(
      shopProfile({
        tools: { test: 'node' },
        checks: [{ name: 'units', slot: 'test', argv: ['node'], timeoutMs: 1000 }],
      }),
    );
    expect(matching).toEqual([]);
  });

  it('freezes paths named literally in check argv (files and create)', () => {
    const argv = ['node', './scripts/Check.MJS', '--file', 'src/price.ts'];
    expect(collectFrozenPaths(shopProfile())).toEqual(EXPECTED_FROZEN);

    const profile = shopProfile({
      files: ['src/price.ts', 'scripts/check.mjs'],
      create: ['scripts/new-check.mjs'],
      checks: [
        { name: 'units', slot: 'test', argv, timeoutMs: 1000 },
        { name: 'extra', argv: ['node', 'scripts/new-check.mjs'], timeoutMs: 1000 },
      ],
      tools: { test: 'node' },
    });
    const frozen = collectFrozenPaths(profile);
    // Bare argv[0] executables (`node`) and option-like tokens (`--file`) are
    // not frozen paths; `./` and case are normalized.
    expect(frozen.map((ref) => ref.path)).toEqual([
      'scripts/check.mjs',
      'src/price.ts',
      'scripts/new-check.mjs',
    ]);
    const issues = semIssues(profile);
    const frozenIssues = issues.filter((i) => i.code === 'CHECK_FROZEN');
    expect(frozenIssues.map((i) => i.path)).toEqual(['files.0', 'files.1', 'create.0']);
    expect(frozenIssues[0]?.message).toContain('check "units"');
    expect(frozenIssues[1]?.message).toContain('check "units"');
    expect(frozenIssues[2]?.message).toContain('check "extra"');
  });

  it('normalizes check tokens as POSIX paths and freezes only exact paths', () => {
    const profile = shopProfile({
      files: ['scripts/check.mjs', 'check.mjs'],
      create: ['scripts/new-check.mjs'],
      checks: [
        { name: 'units', slot: 'test', argv: ['node', 'scripts/./check.mjs'], timeoutMs: 1000 },
        { name: 'other', argv: ['node', 'scripts//new-check.mjs'], timeoutMs: 1000 },
        {
          name: 'direct',
          argv: ['scripts\\runner.cmd', 'scripts\\check.mjs'],
          timeoutMs: 1000,
        },
      ],
    });
    const frozen = collectFrozenPaths(profile);
    // `./`, duplicate separators, backslashes, and `.` segments collapse before
    // lowercasing; the script names are compared as exact repo paths.
    expect(frozen.map((ref) => ref.path)).toEqual([
      'scripts/check.mjs',
      'scripts/new-check.mjs',
      'scripts/runner.cmd',
    ]);
    const frozenIssues = semIssues(profile).filter((i) => i.code === 'CHECK_FROZEN');
    expect(frozenIssues.map((i) => i.path)).toEqual(['files.0', 'create.0']);
    // A check naming `scripts/check.mjs` must not freeze the unrelated root
    // `check.mjs` via a suffix match.
    expect(frozenIssues.some((i) => i.path === 'files.1')).toBe(false);
  });

  it('ignores check tokens that normalize outside the repository', () => {
    const profile = shopProfile({
      checks: [
        {
          name: 'units',
          slot: 'test',
          argv: ['node', '.', './', '..', '../outside.mjs', 'scripts/../../outside.mjs'],
          timeoutMs: 1000,
        },
      ],
    });
    expect(collectFrozenPaths(profile)).toEqual([]);
  });

  it('does not freeze flag values or option-like tokens', () => {
    const profile = shopProfile({
      checks: [
        {
          name: 'units',
          slot: 'test',
          argv: ['node', '--run', '-x', 'value', './test/price.test.ts'],
          timeoutMs: 1000,
        },
      ],
      files: ['src/price.ts', 'test/price.test.ts'],
    });
    const frozen = collectFrozenPaths(profile);
    // Non-flag tokens are frozen conservatively (`value` could name a file);
    // option-like tokens and flags are not.
    expect(frozen.map((ref) => ref.path)).toEqual(['value', 'test/price.test.ts']);
    const issues = semIssues(profile);
    expect(issues.some((i) => i.path === 'files.1' && i.code === 'CHECK_FROZEN')).toBe(true);
  });
});
