import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

// Hook scripts are copied verbatim into every install (npm tarball, plugin
// cache, Windows cmd.exe). Each invariant below has broken a release or a
// Windows runner before: a lost exec bit makes a POSIX hook silently
// unrunnable, CRLF breaks bash shebangs, UTF-8 BOM or non-ASCII bytes in a
// .cmd are decoded in the machine's OEM codepage, and bash-4-only syntax
// dies on macOS's /bin/bash 3.2.

const HOOKS_DIR = path.resolve('hooks');
const NAMES = fs
  .readdirSync(HOOKS_DIR)
  .filter((n) => /\.(sh|cmd|ps1)$/.test(n))
  .sort();
const SH = NAMES.filter((n) => n.endsWith('.sh'));
const CMD = NAMES.filter((n) => n.endsWith('.cmd'));
const PS1 = NAMES.filter((n) => n.endsWith('.ps1'));
const IS_WIN = process.platform === 'win32';

function bytes(name: string): Buffer {
  return fs.readFileSync(path.join(HOOKS_DIR, name));
}

function hasBom(buf: Buffer): boolean {
  return buf.length >= 3 && buf[0] === 0xef && buf[1] === 0xbb && buf[2] === 0xbf;
}

function hasHighBytes(buf: Buffer): boolean {
  for (const b of buf) if (b > 0x7f) return true;
  return false;
}

/** Line numbers with a lone LF or a lone CR (a CRLF pair is fine). */
function badCrlf(buf: Buffer): number[] {
  const bad: number[] = [];
  let line = 1;
  for (let i = 0; i < buf.length; i++) {
    const b = buf[i];
    if (b === 0x0a) {
      if (i === 0 || buf[i - 1] !== 0x0d) bad.push(line);
      line++;
    } else if (b === 0x0d) {
      if (buf[i + 1] !== 0x0a) bad.push(line);
    }
  }
  return bad;
}

describe('hook script hygiene', () => {
  it('covers every hook script variant', () => {
    expect(SH.length).toBeGreaterThanOrEqual(8);
    expect(CMD.length).toBeGreaterThanOrEqual(8);
    expect(PS1.length).toBeGreaterThanOrEqual(4);
  });

  it('POSIX hooks keep their executable bit', () => {
    if (IS_WIN) return;
    for (const name of SH) {
      const mode = fs.statSync(path.join(HOOKS_DIR, name)).mode;
      expect(mode & 0o111, `${name} must be executable (git mode 100755)`).not.toBe(0);
    }
  });

  it('POSIX hooks start with a bash shebang and use LF only', () => {
    for (const name of SH) {
      const buf = bytes(name);
      expect(hasBom(buf), name).toBe(false);
      expect(buf.includes(0x0d), `${name} contains CR`).toBe(false);
      const firstLine = buf.toString('utf8').split('\n', 1)[0];
      expect(firstLine, name).toMatch(/^#!(?:\/usr\/bin\/env bash|\/bin\/bash)$/);
    }
  });

  it('POSIX hooks parse under bash and avoid bash-4-only features', () => {
    const banned: Array<[string, RegExp]> = [
      ['mapfile/readarray (bash 4)', /\b(mapfile|readarray)\b/],
      ['associative arrays (bash 4)', /\b(declare|local|typeset)\s+-A\b/],
      ['${var,,}/${var^^} (bash 4)', /\$\{[A-Za-z_][A-Za-z0-9_]*(,,|\^\^)/],
      ['BASHPID (bash 4)', /\bBASHPID\b/],
      ['wait -n (bash 4.3)', /\bwait\s+-n\b/],
    ];
    for (const name of SH) {
      const file = path.join(HOOKS_DIR, name);
      if (!IS_WIN) {
        expect(
          () => execFileSync('bash', ['-n', file], { stdio: 'pipe' }),
          `${name} failed bash -n`,
        ).not.toThrow();
      }
      const code = fs
        .readFileSync(file, 'utf8')
        .split('\n')
        .filter((line) => !/^\s*#/.test(line))
        .join('\n');
      for (const [label, re] of banned) {
        expect(code, `${name}: ${label}`).not.toMatch(re);
      }
    }
  });

  it('Windows .cmd hooks are ASCII, CRLF, BOM-less', () => {
    for (const name of CMD) {
      const buf = bytes(name);
      expect(hasBom(buf), name).toBe(false);
      expect(hasHighBytes(buf), `${name} must stay ASCII (OEM codepage)`).toBe(false);
      expect(badCrlf(buf), `${name} must use CRLF line endings`).toEqual([]);
      expect(buf.subarray(-2).toString('latin1'), `${name} should end with CRLF`).toBe('\r\n');
    }
  });

  it('Windows .ps1 helpers are ASCII, LF and BOM-less in the repo', () => {
    // The installer prepends the UTF-8 BOM for Windows PowerShell 5.1
    // (withPs1Bom); the checked-in source stays BOM-less so git and Linux
    // tooling read it as plain ASCII.
    for (const name of PS1) {
      const buf = bytes(name);
      expect(hasBom(buf), name).toBe(false);
      expect(hasHighBytes(buf), `${name} must stay ASCII`).toBe(false);
      expect(buf.includes(0x0d), `${name} contains CR`).toBe(false);
    }
  });
});
