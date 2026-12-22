/**
 * Shared Rust platform matrix for npm optional packages and GitHub Release
 * archives (packaging spec §3.1). Used by:
 *   - scripts/stage-npm-publish.mjs
 *   - scripts/verify-npm-stage.mjs
 *   - scripts/verify-binary-arch.mjs
 *
 * Keep this table in sync with the spec and `rust/Cargo.toml` workspace
 * targets. `label` is the npm package suffix / archive suffix; `triple` is the
 * Rust target triple.
 */

import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';

export const TRACE_BIN = 'trace-mcp';
export const LAUNCHER_BIN = 'trace-mcp-launcher';

/** @typedef {{
 *   label: string,
 *   triple: string,
 *   pkg: string,
 *   os: 'darwin' | 'linux' | 'win32',
 *   cpu: 'x64' | 'arm64',
 *   libc: 'glibc' | 'musl' | null,
 *   arch: 'x64' | 'arm64',
 *   binaryFormat: 'macho' | 'elf' | 'pe',
 *   archiveExt: '.tar.gz' | '.zip',
 *   exe: boolean,
 * }} RustTarget */

/** @type {RustTarget[]} */
export const RUST_TARGETS = [
  {
    label: 'darwin-arm64',
    triple: 'aarch64-apple-darwin',
    pkg: '@trace-mcp/cli-darwin-arm64',
    os: 'darwin',
    cpu: 'arm64',
    libc: null,
    arch: 'arm64',
    binaryFormat: 'macho',
    archiveExt: '.tar.gz',
    exe: false,
  },
  {
    label: 'darwin-x64',
    triple: 'x86_64-apple-darwin',
    pkg: '@trace-mcp/cli-darwin-x64',
    os: 'darwin',
    cpu: 'x64',
    libc: null,
    arch: 'x64',
    binaryFormat: 'macho',
    archiveExt: '.tar.gz',
    exe: false,
  },
  {
    label: 'linux-x64-gnu',
    triple: 'x86_64-unknown-linux-gnu',
    pkg: '@trace-mcp/cli-linux-x64-gnu',
    os: 'linux',
    cpu: 'x64',
    libc: 'glibc',
    arch: 'x64',
    binaryFormat: 'elf',
    archiveExt: '.tar.gz',
    exe: false,
  },
  {
    label: 'linux-arm64-gnu',
    triple: 'aarch64-unknown-linux-gnu',
    pkg: '@trace-mcp/cli-linux-arm64-gnu',
    os: 'linux',
    cpu: 'arm64',
    libc: 'glibc',
    arch: 'arm64',
    binaryFormat: 'elf',
    archiveExt: '.tar.gz',
    exe: false,
  },
  {
    label: 'linux-x64-musl',
    triple: 'x86_64-unknown-linux-musl',
    pkg: '@trace-mcp/cli-linux-x64-musl',
    os: 'linux',
    cpu: 'x64',
    libc: 'musl',
    arch: 'x64',
    binaryFormat: 'elf',
    archiveExt: '.tar.gz',
    exe: false,
  },
  {
    label: 'linux-arm64-musl',
    triple: 'aarch64-unknown-linux-musl',
    pkg: '@trace-mcp/cli-linux-arm64-musl',
    os: 'linux',
    cpu: 'arm64',
    libc: 'musl',
    arch: 'arm64',
    binaryFormat: 'elf',
    archiveExt: '.tar.gz',
    exe: false,
  },
  {
    label: 'win32-x64',
    triple: 'x86_64-pc-windows-msvc',
    pkg: '@trace-mcp/cli-win32-x64',
    os: 'win32',
    cpu: 'x64',
    libc: null,
    arch: 'x64',
    binaryFormat: 'pe',
    archiveExt: '.zip',
    exe: true,
  },
];

/** @param {string} label */
export function targetByLabel(label) {
  const match = RUST_TARGETS.find((t) => t.label === label);
  if (!match) {
    throw new Error(
      `Unsupported Rust target label '${label}'. Supported: ${RUST_TARGETS.map((t) => t.label).join(', ')}`,
    );
  }
  return match;
}

/** Archive name for a GitHub Release asset (`trace-mcp-<v>-<label>.tar.gz|zip`). */
export function archiveName(version, label) {
  const target = targetByLabel(label);
  return `trace-mcp-${version}-${label}${target.archiveExt}`;
}

/** Binary filename for a target (`trace-mcp(.exe)` / `trace-mcp-launcher(.exe)`). */
export function binaryName(base, target) {
  return target.exe ? `${base}.exe` : base;
}

/** Unscoped directory name for a platform package (`@scope/name` -> `name`). */
export function packageDirName(pkgName) {
  const idx = pkgName.lastIndexOf('/');
  return idx === -1 ? pkgName : pkgName.slice(idx + 1);
}

/** Expected npm pack tarball name for a scoped package
 *  (`@scope/name` -> `scope-name-<version>.tgz`, matching `npm pack`). */
export function tarballName(target, version) {
  const flat = target.pkg.replace(/^@/, '').replace(/\//g, '-');
  return `${flat}-${version}.tgz`;
}

/** Validate a strict `x.y.z` version string (release versions only). */
export function assertReleaseVersion(version) {
  if (typeof version !== 'string' || !/^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/.test(version)) {
    throw new Error(`Invalid release version: ${JSON.stringify(version)}`);
  }
  return version;
}

/** Read the version from the repository root package.json. */
export function readRootPackage(rootDir) {
  const pkgPath = path.join(rootDir, 'package.json');
  return JSON.parse(fs.readFileSync(pkgPath, 'utf-8'));
}

/** SHA-256 hex digest of a file (streamed). */
export function sha256File(file) {
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

/** Empty directory: remove and recreate (staging scripts own their output dir). */
export function resetDir(dir) {
  fs.rmSync(dir, { recursive: true, force: true });
  fs.mkdirSync(dir, { recursive: true });
}

/** Recursively find a file by basename under `dir`. */
export function findFileRecursive(dir, basename) {
  if (!fs.existsSync(dir)) return null;
  const entries = fs.readdirSync(dir, { withFileTypes: true });
  for (const entry of entries) {
    const full = path.join(dir, entry.name);
    if (entry.isFile() && entry.name === basename) return full;
    if (entry.isDirectory()) {
      const nested = findFileRecursive(full, basename);
      if (nested) return nested;
    }
  }
  return null;
}
