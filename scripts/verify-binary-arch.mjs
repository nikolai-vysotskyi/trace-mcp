#!/usr/bin/env node

/**
 * verify-binary-arch.mjs — verify a Rust release binary's executable format and
 * architecture, and audit its dynamic dependencies (packaging spec §6.3/§7.2).
 *
 * Checks:
 *   - Mach-O (thin 32/64, LE/BE) and universal fat binaries;
 *   - ELF class/endian/machine (x86_64, aarch64);
 *   - PE/COFF machine (x64, arm64);
 *   - the detected format/arch matches the target slot (universal binaries are
 *     rejected for arch-specific slots so one target can never ship another's
 *     binary);
 *   - optional `--audit` dependency checks: Mach-O `otool -L`, ELF
 *     `readelf -d`, PE `objdump -p`/`dumpbin /dependents`, failing on
 *     libsqlite3/OpenSSL/Node or unexpected dynamic libraries (musl must be
 *     static).
 *
 * Usage:
 *   node scripts/verify-binary-arch.mjs --target darwin-arm64 --file path/to/trace-mcp [--file ...] [--audit] [--json]
 *
 * Exits non-zero and lists problems on any mismatch or audit failure.
 */

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import { RUST_TARGETS, targetByLabel } from './rust-package-matrix.mjs';

const __filename = fileURLToPath(import.meta.url);

const CPU_TYPE_X86 = 7;
const CPU_TYPE_ARM = 12;
const CPU_TYPE_X86_64 = 0x01000007;
const CPU_TYPE_ARM64 = 0x0100000c;

const ELF_MACHINES = new Map([
  [3, 'x86'],
  [40, 'arm'],
  [62, 'x64'],
  [183, 'arm64'],
]);

const PE_MACHINES = new Map([
  [0x014c, 'x86'],
  [0x8664, 'x64'],
  [0xaa64, 'arm64'],
]);

function machoCpuName(cputype) {
  if (cputype === CPU_TYPE_X86_64) return 'x64';
  if (cputype === CPU_TYPE_ARM64) return 'arm64';
  if (cputype === CPU_TYPE_X86) return 'x86';
  if (cputype === CPU_TYPE_ARM) return 'arm';
  return `unknown(0x${(cputype >>> 0).toString(16)})`;
}

/** Parse a Mach-O or universal (fat) binary header. Returns null if not Mach-O. */
export function parseMachO(buf) {
  if (buf.length < 8) return null;
  const be32 = (off) => buf.readUInt32BE(off);
  const le32 = (off) => buf.readUInt32LE(off);
  const magicBE = be32(0);
  const magicLE = le32(0);
  // Fat headers are big-endian on disk (ca fe ba be / ca fe ba bf).
  if (magicBE === 0xcafebabe || magicBE === 0xcafebabf) {
    const is64 = magicBE === 0xcafebabf;
    const nfat = be32(4);
    if (nfat === 0 || nfat > 64 || buf.length < 8 + nfat * (is64 ? 32 : 20)) {
      throw new Error('Invalid Mach-O universal header');
    }
    const arches = [];
    for (let i = 0; i < nfat; i += 1) {
      const entry = 8 + i * (is64 ? 32 : 20);
      arches.push(machoCpuName(be32(entry)));
    }
    return {
      format: 'macho',
      arches,
      universal: nfat > 1,
      kind: is64 ? 'fat64' : 'fat',
    };
  }
  // Thin Mach-O: MH_MAGIC[_64] is little-endian on disk; CIGAM big-endian.
  if (magicLE === 0xfeedfacf || magicLE === 0xfeedface) {
    return {
      format: 'macho',
      arches: [machoCpuName(le32(4))],
      universal: false,
      kind: magicLE === 0xfeedfacf ? 'macho64' : 'macho32',
    };
  }
  if (magicBE === 0xfeedfacf || magicBE === 0xfeedface) {
    return {
      format: 'macho',
      arches: [machoCpuName(be32(4))],
      universal: false,
      kind: magicBE === 0xfeedfacf ? 'macho64' : 'macho32',
    };
  }
  return null;
}

/** Parse an ELF header. Returns null if not ELF. */
export function parseElf(buf) {
  if (buf.length < 20) return null;
  if (!(buf[0] === 0x7f && buf[1] === 0x45 && buf[2] === 0x4c && buf[3] === 0x46)) return null;
  const elfClass = buf[4] === 2 ? 64 : buf[4] === 1 ? 32 : 0;
  const endian = buf[5] === 2 ? 'be' : 'le';
  const machine = endian === 'be' ? buf.readUInt16BE(18) : buf.readUInt16LE(18);
  return {
    format: 'elf',
    arches: [ELF_MACHINES.get(machine) ?? `unknown(${machine})`],
    universal: false,
    kind: `elf${elfClass}`,
    machine,
    endian,
  };
}

/** Parse a PE/COFF executable header. Returns null if not PE. */
export function parsePe(buf) {
  if (buf.length < 0x40) return null;
  if (!(buf[0] === 0x4d && buf[1] === 0x5a)) return null; // MZ
  const peOff = buf.readUInt32LE(0x3c);
  if (peOff + 6 > buf.length) throw new Error('Invalid PE header offset');
  if (
    !(
      buf[peOff] === 0x50 &&
      buf[peOff + 1] === 0x45 &&
      buf[peOff + 2] === 0 &&
      buf[peOff + 3] === 0
    )
  ) {
    throw new Error('Missing PE signature');
  }
  const machine = buf.readUInt16LE(peOff + 4);
  return {
    format: 'pe',
    arches: [PE_MACHINES.get(machine) ?? `unknown(0x${machine.toString(16)})`],
    universal: false,
    kind: 'pe',
    machine,
  };
}

/** Detect binary format/s architectures; throws when unrecognized. */
export function detectBinaryInfo(buf) {
  const macho = parseMachO(buf);
  if (macho) return macho;
  const elf = parseElf(buf);
  if (elf) return elf;
  const pe = parsePe(buf);
  if (pe) return pe;
  throw new Error('Unrecognized binary format (expected Mach-O, ELF or PE)');
}

// ---------------------------------------------------------------------------
// Dependency auditing
// ---------------------------------------------------------------------------

/** Parse `otool -L` output into linked library paths. */
export function parseOtoolLibraries(output) {
  const libs = [];
  const lines = output.split('\n');
  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i].trim();
    if (!line) continue;
    if (line.endsWith(':') && i === 0) continue;
    // Lines look like: `/usr/lib/libSystem.B.dylib (compatibility version ...)`
    const match = line.match(/^(\S+)\s+\(compatibility version/);
    if (match) libs.push(match[1]);
  }
  return libs;
}

const FORBIDDEN_LIB_SUBSTRINGS = ['sqlite3', 'libssl', 'libcrypto', 'libnode'];

export function auditMachOLibraries(libs) {
  const problems = [];
  for (const lib of libs) {
    const lower = lib.toLowerCase();
    for (const forbidden of FORBIDDEN_LIB_SUBSTRINGS) {
      if (lower.includes(forbidden)) {
        problems.push(`forbidden Mach-O dependency '${lib}' (${forbidden})`);
      }
    }
    if (
      !lib.startsWith('/usr/lib/') &&
      !lib.startsWith('/System/Library/') &&
      !lib.startsWith('@rpath/') &&
      !lib.startsWith('@loader_path/') &&
      !lib.startsWith('@executable_path/')
    ) {
      problems.push(`unexpected non-system Mach-O dependency '${lib}'`);
    }
  }
  return problems;
}

/** Parse `readelf -d` output into DT_NEEDED library names. */
export function parseReadelfNeeded(output) {
  const needed = [];
  for (const line of output.split('\n')) {
    const match = line.match(/\(NEEDED\)\s+Shared library: \[([^\]]+)\]/);
    if (match) needed.push(match[1]);
  }
  return needed;
}

const ELF_ALLOWED_PREFIXES = [
  'libc.so',
  'libm.so',
  'libdl.so',
  'libpthread.so',
  'librt.so',
  'libgcc_s.so',
  'libstdc++.so',
  'ld-linux',
  'ld-musl',
];

export function auditElfNeeded(needed, { musl = false } = {}) {
  const problems = [];
  if (musl && needed.length > 0) {
    problems.push(
      `musl target must be statically linked but has NEEDED entries: ${needed.join(', ')}`,
    );
  }
  for (const lib of needed) {
    const lower = lib.toLowerCase();
    for (const forbidden of FORBIDDEN_LIB_SUBSTRINGS) {
      if (lower.includes(forbidden)) {
        problems.push(`forbidden ELF dependency '${lib}' (${forbidden})`);
      }
    }
    if (musl) continue;
    if (!ELF_ALLOWED_PREFIXES.some((prefix) => lib.startsWith(prefix))) {
      problems.push(`unexpected ELF dynamic dependency '${lib}'`);
    }
  }
  return problems;
}

/** Parse PE dependency output (`objdump -p` / `dumpbin /dependents`). */
export function parsePeDlls(output) {
  const dlls = new Set();
  for (const match of output.matchAll(/DLL Name:\s*(\S+)/gi)) {
    dlls.add(match[1]);
  }
  for (const line of output.split('\n')) {
    const trimmed = line.trim();
    if (/^[A-Za-z0-9_.-]+\.dll$/i.test(trimmed)) dlls.add(trimmed);
  }
  return [...dlls];
}

const PE_ALLOWED_RE =
  /^(kernel32|kernelbase|user32|advapi32|ws2_32|bcrypt|ntdll|ole32|shell32|rpcrt4|iphlpapi|dbghelp|vcruntime\d*|msvcp\d*|ucrtbase)\.dll$/i;

export function auditPeDlls(dlls) {
  const problems = [];
  for (const dll of dlls) {
    const lower = dll.toLowerCase();
    for (const forbidden of FORBIDDEN_LIB_SUBSTRINGS) {
      if (lower.includes(forbidden)) {
        problems.push(`forbidden PE dependency '${dll}' (${forbidden})`);
      }
    }
    if (
      !PE_ALLOWED_RE.test(dll) &&
      !lower.startsWith('api-ms-win-') &&
      !lower.startsWith('ext-ms-win-')
    ) {
      problems.push(`unexpected PE dynamic dependency '${dll}'`);
    }
  }
  return problems;
}

function runTool(command, args) {
  const result = spawnSync(command, args, { encoding: 'utf-8' });
  if (result.error && result.error.code === 'ENOENT') return { missing: true };
  if (result.error) return { error: result.error.message };
  if (result.status !== 0) {
    return {
      error: (result.stderr || result.stdout || `${command} exited ${result.status}`).trim(),
    };
  }
  return { stdout: result.stdout ?? '', stderr: result.stderr ?? '' };
}

/** Audit dynamic dependencies of a binary for a target. */
export function dependencyAudit(file, target, detectedFormat, run = runTool) {
  const problems = [];
  const format = detectedFormat ?? target.binaryFormat;
  if (format === 'macho') {
    const res = run('otool', ['-L', file]);
    if (res.missing) return { tool: 'otool', skipped: true, problems };
    if (res.error)
      return { tool: 'otool', skipped: false, problems: [`otool -L failed: ${res.error}`] };
    problems.push(...auditMachOLibraries(parseOtoolLibraries(res.stdout)));
    return { tool: 'otool', skipped: false, problems };
  }
  if (format === 'elf') {
    const res = run('readelf', ['-d', file]);
    if (res.missing) return { tool: 'readelf', skipped: true, problems };
    if (res.error) {
      return { tool: 'readelf', skipped: false, problems: [`readelf -d failed: ${res.error}`] };
    }
    problems.push(
      ...auditElfNeeded(parseReadelfNeeded(res.stdout), { musl: target.libc === 'musl' }),
    );
    return { tool: 'readelf', skipped: false, problems };
  }
  if (format === 'pe') {
    let res = run('objdump', ['-p', file]);
    let tool = 'objdump';
    if (res.missing || res.error) {
      const dumpbin = run('dumpbin', ['/dependents', file]);
      if (!dumpbin.missing && !dumpbin.error) {
        res = dumpbin;
        tool = 'dumpbin';
      }
    }
    if (res.missing) return { tool: 'objdump/dumpbin', skipped: true, problems };
    if (res.error) {
      return {
        tool,
        skipped: false,
        problems: [`${tool} dependency listing failed: ${res.error}`],
      };
    }
    problems.push(...auditPeDlls(parsePeDlls(res.stdout)));
    return { tool, skipped: false, problems };
  }
  return { tool: 'none', skipped: true, problems };
}

/**
 * Verify one binary against a target slot.
 * @param {{ file: string, target: ReturnType<typeof targetByLabel> | string, audit?: boolean, auditRunner?: Function }} opts
 */
export function verifyBinaryArch({ file, target, audit = false, auditRunner }) {
  const resolvedTarget = typeof target === 'string' ? targetByLabel(target) : target;
  const problems = [];
  let info = null;
  let buf;
  try {
    buf = fs.readFileSync(file);
    info = detectBinaryInfo(buf);
  } catch (err) {
    return {
      ok: false,
      target: resolvedTarget.label,
      file,
      info: null,
      audit: null,
      problems: [err.message],
    };
  }
  if (info.format !== resolvedTarget.binaryFormat) {
    problems.push(
      `binary format '${info.format}' does not match expected '${resolvedTarget.binaryFormat}' for ${resolvedTarget.label}`,
    );
  }
  if (info.arches.length > 1) {
    problems.push(
      `universal binary (${info.arches.join('+')}) is not allowed in the arch-specific ${resolvedTarget.label} slot`,
    );
  } else if (info.arches.length === 0) {
    problems.push('binary header contains no architecture');
  } else if (info.arches[0] !== resolvedTarget.arch) {
    problems.push(
      `architecture '${info.arches[0]}' does not match expected '${resolvedTarget.arch}' for ${resolvedTarget.label}`,
    );
  }
  let auditResult = null;
  if (audit) {
    auditResult = dependencyAudit(file, resolvedTarget, info.format, auditRunner);
    problems.push(...auditResult.problems);
    // Fail closed: an explicitly requested audit that could not run (tool
    // absent on this runner) must not report success.
    if (auditResult.skipped) {
      problems.push(
        `dependency audit skipped for ${resolvedTarget.label}: ${auditResult.tool} not available`,
      );
    }
  }
  return {
    ok: problems.length === 0,
    target: resolvedTarget.label,
    file,
    info,
    audit: auditResult,
    problems,
  };
}

function parseArgs(argv) {
  const opts = { files: [] };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const take = () => {
      const value = argv[i + 1];
      if (value === undefined) throw new Error(`Missing value for ${arg}`);
      i += 1;
      return value;
    };
    switch (arg) {
      case '--target':
        opts.target = take();
        break;
      case '--file':
        opts.files.push(path.resolve(take()));
        break;
      case '--audit':
        opts.audit = true;
        break;
      case '--json':
        opts.json = true;
        break;
      case '--list-targets':
        opts.listTargets = true;
        break;
      case '--help':
      case '-h':
        opts.help = true;
        break;
      default:
        throw new Error(`Unknown argument: ${arg}`);
    }
  }
  return opts;
}

function main() {
  let opts;
  try {
    opts = parseArgs(process.argv.slice(2));
  } catch (err) {
    console.error(`verify-binary-arch: ${err.message}`);
    process.exit(1);
  }
  if (opts.help) {
    console.log(
      'usage: node scripts/verify-binary-arch.mjs --target <label> --file <path> [--file ...] [--audit] [--json]',
    );
    return;
  }
  if (opts.listTargets) {
    for (const target of RUST_TARGETS) {
      console.log(`${target.label}\t${target.triple}\t${target.pkg}`);
    }
    return;
  }
  if (!opts.target || opts.files.length === 0) {
    console.error('verify-binary-arch: --target and at least one --file are required');
    process.exit(1);
  }
  let target;
  try {
    target = targetByLabel(opts.target);
  } catch (err) {
    console.error(`verify-binary-arch: ${err.message}`);
    process.exit(1);
  }
  const results = opts.files.map((file) => verifyBinaryArch({ file, target, audit: opts.audit }));
  const ok = results.every((r) => r.ok);
  if (opts.json) {
    console.log(JSON.stringify({ ok, target: target.label, results }, null, 2));
  } else if (ok) {
    for (const r of results) {
      console.log(
        `OK ${r.target}: ${path.basename(r.file)} (${r.info.format} ${r.info.arches.join('+')})`,
      );
    }
  } else {
    for (const r of results) {
      for (const problem of r.problems) {
        console.error(`FAIL ${r.target}: ${path.basename(r.file)}: ${problem}`);
      }
    }
  }
  if (!ok) process.exit(1);
}

if (process.argv[1] && path.resolve(process.argv[1]) === __filename) {
  main();
}
