#!/usr/bin/env node

/**
 * verify-npm-stage.mjs — fail closed on a malformed Rust npm publish stage
 * (packaging spec §3.3): every one of the seven optional platform packages
 * must exist with the exact release version, correct os/cpu/libc metadata,
 * both binaries and LICENSE, and no unsupported target may be staged or
 * packed. With `--tarballs <dir>` it also checks each packed `.tgz` contains
 * the binaries and matching manifest.
 *
 * Usage:
 *   node scripts/verify-npm-stage.mjs --stage build/npm-stage \
 *     [--version 3.48.1] [--tarballs build/npm-tarballs] [--json]
 *
 * Exits non-zero and lists every problem when anything is missing/wrong.
 */

import { spawnSync } from 'node:child_process';
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

import {
  LAUNCHER_BIN,
  RUST_TARGETS,
  TRACE_BIN,
  assertReleaseVersion,
  binaryName,
  packageDirName,
  tarballName,
} from './rust-package-matrix.mjs';

/** Expected platform package directory/tarball names for a version. */
export function expectedTargetPackages(version) {
  return RUST_TARGETS.map((target) => ({
    target,
    dirName: packageDirName(target.pkg),
    tarball: tarballName(target, version),
    binaries: [binaryName(TRACE_BIN, target), binaryName(LAUNCHER_BIN, target)],
  }));
}

function listDirNames(dir) {
  if (!fs.existsSync(dir)) return [];
  return fs
    .readdirSync(dir, { withFileTypes: true })
    .filter((entry) => entry.isDirectory())
    .map((entry) => entry.name);
}

function runTar(args) {
  const result = spawnSync('tar', args, { encoding: 'utf-8', maxBuffer: 16 * 1024 * 1024 });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error(`tar ${args.join(' ')} failed: ${(result.stderr || '').trim()}`);
  }
  return result.stdout;
}

/**
 * Verify a packed tarball has the expected manifest and both binaries.
 * @param {string} tarball absolute path
 * @param {ReturnType<typeof expectedTargetPackages>[number]} expected
 * @param {string} version
 * @returns {string[]} problems
 */
export function verifyTarball(tarball, expected, version) {
  const problems = [];
  const name = path.basename(tarball);
  let entries;
  try {
    entries = runTar(['-tzf', tarball])
      .split('\n')
      .map((line) => line.trim())
      .filter(Boolean);
  } catch (err) {
    return [`${name}: could not list tarball contents (${err.message})`];
  }
  for (const entry of [
    'package/package.json',
    'package/LICENSE',
    ...expected.binaries.map((bin) => `package/bin/${bin}`),
  ]) {
    if (!entries.includes(entry)) {
      problems.push(`${name}: missing tar entry '${entry}'`);
    }
  }
  let manifest;
  try {
    manifest = JSON.parse(runTar(['-xOzf', tarball, 'package/package.json']));
  } catch (err) {
    problems.push(`${name}: could not read package/package.json (${err.message})`);
  }
  if (manifest) {
    if (manifest.name !== expected.target.pkg) {
      problems.push(
        `${name}: package.json name '${manifest.name}' != expected '${expected.target.pkg}'`,
      );
    }
    if (manifest.version !== version) {
      problems.push(`${name}: package.json version '${manifest.version}' != '${version}'`);
    }
  }
  for (const binary of expected.binaries) {
    try {
      const bytes = spawnSync('tar', ['-xOzf', tarball, `package/bin/${binary}`], {
        maxBuffer: 64 * 1024 * 1024,
      });
      if (bytes.status !== 0 || !bytes.stdout || bytes.stdout.length === 0) {
        problems.push(`${name}: binary package/bin/${binary} is empty`);
      }
    } catch (err) {
      problems.push(`${name}: could not read package/bin/${binary} (${err.message})`);
    }
  }
  return problems;
}

/**
 * @param {{ stageDir: string, version?: string, tarballsDir?: string }} opts
 * @returns {{ ok: boolean, version: string, problems: string[], checked: string[] }}
 */
const __filename = fileURLToPath(import.meta.url);

export function verifyNpmStage({ stageDir, version, tarballsDir }) {
  const problems = [];
  const checked = [];
  if (!stageDir || !fs.existsSync(stageDir)) {
    return {
      ok: false,
      version: version ?? '',
      problems: [`Stage directory not found: ${stageDir}`],
      checked,
    };
  }
  const rootManifestPath = path.join(stageDir, 'root', 'package.json');
  let rootManifest = null;
  if (!fs.existsSync(rootManifestPath)) {
    problems.push(`Missing staged root manifest: ${rootManifestPath}`);
  } else {
    try {
      rootManifest = JSON.parse(fs.readFileSync(rootManifestPath, 'utf-8'));
    } catch (err) {
      problems.push(`Invalid staged root manifest JSON: ${err.message}`);
    }
  }
  let resolvedVersion = version ?? rootManifest?.version;
  if (!resolvedVersion) {
    problems.push('Cannot determine release version (pass --version or provide root/package.json)');
    return { ok: false, version: '', problems, checked };
  }
  try {
    assertReleaseVersion(resolvedVersion);
  } catch (err) {
    problems.push(err.message);
    return { ok: false, version: resolvedVersion, problems, checked };
  }
  if (rootManifest) {
    if (rootManifest.version !== resolvedVersion) {
      problems.push(
        `root manifest version '${rootManifest.version}' != release version '${resolvedVersion}'`,
      );
    }
    const optional = rootManifest.optionalDependencies ?? {};
    for (const target of RUST_TARGETS) {
      const pinned = optional[target.pkg];
      if (pinned !== resolvedVersion) {
        problems.push(
          `root manifest optionalDependencies['${target.pkg}'] = ${JSON.stringify(pinned)} (expected exact '${resolvedVersion}')`,
        );
      }
    }
    // The two pre-existing optional dependencies must still be present.
    for (const existing of ['@huggingface/transformers', 'sqlite-vec']) {
      if (!(existing in optional)) {
        problems.push(`root manifest lost existing optionalDependency '${existing}'`);
      }
    }
  }

  const expected = expectedTargetPackages(resolvedVersion);
  const packagesDir = path.join(stageDir, 'packages');
  const expectedDirs = new Set(expected.map((e) => e.dirName));
  const actualDirs = listDirNames(packagesDir);
  for (const dir of actualDirs) {
    if (!expectedDirs.has(dir)) {
      problems.push(
        `Unexpected staged package directory for an unsupported target: packages/${dir}`,
      );
    }
  }

  let stageManifest = null;
  const stageManifestPath = path.join(stageDir, 'stage-manifest.json');
  if (fs.existsSync(stageManifestPath)) {
    try {
      stageManifest = JSON.parse(fs.readFileSync(stageManifestPath, 'utf-8'));
      if (stageManifest.version !== resolvedVersion) {
        problems.push(
          `stage-manifest.json version '${stageManifest.version}' != '${resolvedVersion}'`,
        );
      }
    } catch (err) {
      problems.push(`Invalid stage-manifest.json: ${err.message}`);
    }
  }

  for (const item of expected) {
    const { target, dirName, binaries } = item;
    const pkgDir = path.join(packagesDir, dirName);
    checked.push(dirName);
    if (!fs.existsSync(pkgDir)) {
      problems.push(`Missing platform package directory: packages/${dirName}`);
      continue;
    }
    const manifestPath = path.join(pkgDir, 'package.json');
    if (!fs.existsSync(manifestPath)) {
      problems.push(`packages/${dirName}: missing package.json`);
    } else {
      let manifest;
      try {
        manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf-8'));
      } catch (err) {
        problems.push(`packages/${dirName}: invalid package.json (${err.message})`);
      }
      if (manifest) {
        if (manifest.name !== target.pkg) {
          problems.push(`packages/${dirName}: name '${manifest.name}' != '${target.pkg}'`);
        }
        if (manifest.version !== resolvedVersion) {
          problems.push(
            `packages/${dirName}: version '${manifest.version}' != '${resolvedVersion}'`,
          );
        }
        if (manifest.license !== 'MIT') {
          problems.push(`packages/${dirName}: license '${manifest.license}' != 'MIT'`);
        }
        if (JSON.stringify(manifest.os) !== JSON.stringify([target.os])) {
          problems.push(
            `packages/${dirName}: os ${JSON.stringify(manifest.os)} != ['${target.os}']`,
          );
        }
        if (JSON.stringify(manifest.cpu) !== JSON.stringify([target.cpu])) {
          problems.push(
            `packages/${dirName}: cpu ${JSON.stringify(manifest.cpu)} != ['${target.cpu}']`,
          );
        }
        if (target.libc) {
          if (JSON.stringify(manifest.libc) !== JSON.stringify([target.libc])) {
            problems.push(
              `packages/${dirName}: libc ${JSON.stringify(manifest.libc)} != ['${target.libc}']`,
            );
          }
        } else if (manifest.libc !== undefined) {
          problems.push(
            `packages/${dirName}: unexpected libc field ${JSON.stringify(manifest.libc)}`,
          );
        }
        const files = Array.isArray(manifest.files) ? manifest.files : [];
        for (const required of [...binaries.map((bin) => `bin/${bin}`), 'LICENSE']) {
          if (!files.includes(required)) {
            problems.push(`packages/${dirName}: files[] missing '${required}'`);
          }
        }
        if (manifest.publishConfig?.access !== 'public') {
          problems.push(`packages/${dirName}: publishConfig.access must be 'public'`);
        }
        if (manifest.publishConfig?.provenance !== true) {
          problems.push(`packages/${dirName}: publishConfig.provenance must be true`);
        }
      }
    }
    for (const binary of binaries) {
      const binPath = path.join(pkgDir, 'bin', binary);
      let stat = null;
      try {
        stat = fs.lstatSync(binPath);
      } catch {
        problems.push(`packages/${dirName}: missing binary bin/${binary}`);
        continue;
      }
      if (stat.isSymbolicLink() || !stat.isFile()) {
        problems.push(`packages/${dirName}: bin/${binary} must be a regular file`);
      } else if (stat.size === 0) {
        problems.push(`packages/${dirName}: bin/${binary} is empty`);
      } else if (process.platform !== 'win32' && (stat.mode & 0o111) === 0) {
        problems.push(`packages/${dirName}: bin/${binary} is not executable`);
      }
    }
    const license = path.join(pkgDir, 'LICENSE');
    if (!fs.existsSync(license) || fs.statSync(license).size === 0) {
      problems.push(`packages/${dirName}: missing or empty LICENSE`);
    }
  }

  // Cross-check staged checksums against stage-manifest.json when present.
  if (stageManifest && Array.isArray(stageManifest.targets)) {
    for (const item of expected) {
      const recorded = stageManifest.targets.find((t) => t.label === item.target.label);
      if (!recorded) {
        problems.push(`stage-manifest.json missing target '${item.target.label}'`);
        continue;
      }
      for (const binary of item.binaries) {
        const expectedDigest = recorded.binaries?.[binary]?.sha256;
        const binPath = path.join(packagesDir, item.dirName, 'bin', binary);
        if (!expectedDigest) {
          problems.push(`stage-manifest.json missing checksum for ${item.dirName}/bin/${binary}`);
          continue;
        }
        if (!fs.existsSync(binPath)) continue;
        const actual = crypto.createHash('sha256').update(fs.readFileSync(binPath)).digest('hex');
        if (actual !== expectedDigest) {
          problems.push(
            `packages/${item.dirName}: bin/${binary} checksum mismatch (stage-manifest ${expectedDigest}, actual ${actual})`,
          );
        }
      }
    }
  }

  if (tarballsDir) {
    if (!fs.existsSync(tarballsDir)) {
      problems.push(`Tarballs directory not found: ${tarballsDir}`);
    } else {
      const expectedTarballs = new Map(expected.map((e) => [e.tarball, e]));
      for (const item of expected) {
        const tarballPath = path.join(tarballsDir, item.tarball);
        if (!fs.existsSync(tarballPath)) {
          problems.push(`Missing platform tarball: ${item.tarball}`);
          continue;
        }
        problems.push(...verifyTarball(tarballPath, item, resolvedVersion));
      }
      const actualTarballs = fs.readdirSync(tarballsDir).filter((name) => name.endsWith('.tgz'));
      for (const name of actualTarballs) {
        if (!expectedTarballs.has(name) && name.startsWith('trace-mcp-cli-')) {
          problems.push(`Unexpected platform tarball for an unsupported target: ${name}`);
        }
      }
    }
  }

  return {
    ok: problems.length === 0,
    version: resolvedVersion,
    problems,
    checked,
  };
}

function parseArgs(argv) {
  const opts = {};
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const take = () => {
      const value = argv[i + 1];
      if (value === undefined) throw new Error(`Missing value for ${arg}`);
      i += 1;
      return value;
    };
    switch (arg) {
      case '--stage':
        opts.stageDir = path.resolve(take());
        break;
      case '--version':
        opts.version = take();
        break;
      case '--tarballs':
        opts.tarballsDir = path.resolve(take());
        break;
      case '--json':
        opts.json = true;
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
    console.error(`verify-npm-stage: ${err.message}`);
    process.exit(1);
  }
  if (opts.help) {
    console.log(
      'usage: node scripts/verify-npm-stage.mjs --stage <dir> [--version <v>] [--tarballs <dir>] [--json]',
    );
    return;
  }
  if (!opts.stageDir) {
    console.error('verify-npm-stage: --stage is required');
    process.exit(1);
  }
  const result = verifyNpmStage(opts);
  if (opts.json) {
    console.log(JSON.stringify(result, null, 2));
  } else if (result.ok) {
    console.log(
      `npm stage OK: ${result.checked.length} platform packages verified for ${result.version}`,
    );
  } else {
    console.error(`npm stage verification failed (${result.problems.length} problem(s)):`);
    for (const problem of result.problems) console.error(`  - ${problem}`);
  }
  if (!result.ok) process.exit(1);
}

if (process.argv[1] && path.resolve(process.argv[1]) === __filename) {
  main();
}
