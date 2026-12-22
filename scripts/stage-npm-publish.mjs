#!/usr/bin/env node

/**
 * stage-npm-publish.mjs — stage the seven Rust optional platform packages plus
 * the publish-time root `trace-mcp` manifest (packaging spec §3.2/§3.3).
 *
 * Why a staging script instead of source `optionalDependencies`:
 *   - release-please's Node strategy does not update pnpm-lock.yaml, so exact
 *     optional pins in source package.json would break `pnpm install
 *     --frozen-lockfile` in CI;
 *   - the root package must reference platform packages at the exact release
 *     version only *after* those packages are published.
 *
 * This script never mutates the source package.json or pnpm-lock.yaml. It
 * writes a self-contained publish tree under `--out`:
 *
 *   <out>/
 *     root/package.json            # staged root manifest with exact optional pins
 *     packages/<pkg>/package.json  # one per platform target
 *     packages/<pkg>/bin/trace-mcp(.exe)
 *     packages/<pkg>/bin/trace-mcp-launcher(.exe)
 *     packages/<pkg>/LICENSE
 *     stage-manifest.json          # checksums + paths for verify-npm-stage
 *
 * Usage:
 *   node scripts/stage-npm-publish.mjs \
 *     --binaries-dir release-binaries \
 *     --out build/npm-stage \
 *     [--version 3.48.1] [--json]
 *
 * `--binaries-dir` layout:
 *   - `<dir>/<label>/trace-mcp` + `trace-mcp-launcher` (already extracted), or
 *   - `<dir>/trace-mcp-<version>-<label>.tar.gz` / `.zip` archives (extracted
 *     with `tar`, which handles both tar.gz and zip on macOS/Windows; Linux
 *     zip uses `unzip` when available).
 *
 * Publishing order (implemented by the gated release workflow, not here):
 * publish the seven platform packages first, then the staged root package
 * with `npm publish --provenance --access public`.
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
  archiveName,
  assertReleaseVersion,
  binaryName,
  findFileRecursive,
  packageDirName,
  readRootPackage,
  resetDir,
  tarballName,
} from './rust-package-matrix.mjs';

const __filename = fileURLToPath(import.meta.url);
const __dirname = path.dirname(__filename);
const DEFAULT_ROOT = path.resolve(__dirname, '..');

/** Build the platform package.json manifest for one target (spec §3.2). */
export function buildPlatformManifest(target, version) {
  const manifest = {
    name: target.pkg,
    version,
    license: 'MIT',
    os: [target.os],
    cpu: [target.cpu],
    ...(target.libc ? { libc: [target.libc] } : {}),
    files: [
      `bin/${binaryName(TRACE_BIN, target)}`,
      `bin/${binaryName(LAUNCHER_BIN, target)}`,
      'LICENSE',
    ],
    publishConfig: { access: 'public', provenance: true },
  };
  return manifest;
}

/**
 * Build the publish-time root manifest from source package.json: exact
 * version pins for all seven platform packages appended to existing
 * optionalDependencies (which stay untouched, e.g. transformers/sqlite-vec).
 */
export function buildRootManifest(sourceManifest, version, targets = RUST_TARGETS) {
  const manifest = JSON.parse(JSON.stringify(sourceManifest));
  manifest.version = version;
  const optional = { ...(sourceManifest.optionalDependencies ?? {}) };
  for (const target of targets) {
    optional[target.pkg] = version;
  }
  manifest.optionalDependencies = optional;
  return manifest;
}

function sha256File(file) {
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

function extractArchive(archive, destDir) {
  fs.mkdirSync(destDir, { recursive: true });
  if (archive.endsWith('.zip')) {
    const unzip = spawnSync('unzip', ['-o', '-q', archive, '-d', destDir], {
      stdio: 'pipe',
    });
    if (unzip.status === 0) return;
    const tar = spawnSync('tar', ['-xf', archive, '-C', destDir], { stdio: 'pipe' });
    if (tar.status !== 0) {
      throw new Error(
        `Could not extract zip ${archive}: unzip exited ${unzip.status}, tar exited ${tar.status}`,
      );
    }
    return;
  }
  const tar = spawnSync('tar', ['-xzf', archive, '-C', destDir], { stdio: 'pipe' });
  if (tar.status !== 0) {
    throw new Error(
      `Could not extract ${archive}: tar exited ${tar.status}${tar.stderr ? ` (${tar.stderr.toString().trim()})` : ''}`,
    );
  }
}

/**
 * Locate one target's two binaries in `binariesDir`, extracting the release
 * archive when only the archive is present.
 */
function resolveTargetBinaries({ binariesDir, target, version, extractDir }) {
  const names = [binaryName(TRACE_BIN, target), binaryName(LAUNCHER_BIN, target)];
  const directDir = path.join(binariesDir, target.label);
  let searchDir = directDir;
  const directOk = names.every((name) => {
    const candidate = path.join(directDir, name);
    return fs.existsSync(candidate) && fs.statSync(candidate).isFile();
  });
  if (!directOk) {
    const archive = path.join(binariesDir, archiveName(version, target.label));
    if (!fs.existsSync(archive)) {
      throw new Error(
        `Missing Rust binaries for ${target.label}: expected ${names.join(' and ')} under ${directDir}, or archive ${archive}`,
      );
    }
    extractArchive(archive, extractDir);
    searchDir = extractDir;
  }
  const resolved = {};
  for (const name of names) {
    const file = path.join(searchDir, name);
    const found = fs.existsSync(file) && fs.statSync(file).isFile()
      ? file
      : findFileRecursive(searchDir, name);
    if (!found) {
      throw new Error(`Missing binary '${name}' for ${target.label} under ${searchDir}`);
    }
    const stat = fs.statSync(found);
    if (!stat.isFile() || stat.size === 0) {
      throw new Error(`Binary '${found}' for ${target.label} is empty or not a regular file`);
    }
    resolved[name] = found;
  }
  return resolved;
}

/**
 * Stage all platform packages and the root manifest.
 *
 * @param {{
 *   rootDir?: string,
 *   version?: string,
 *   binariesDir: string,
 *   outDir: string,
 *   targets?: import('./rust-package-matrix.mjs').RustTarget[],
 * }} opts
 */
export function stageNpmPublish({
  rootDir = DEFAULT_ROOT,
  version,
  binariesDir,
  outDir,
  targets = RUST_TARGETS,
}) {
  if (!binariesDir) throw new Error('stageNpmPublish requires binariesDir');
  if (!outDir) throw new Error('stageNpmPublish requires outDir');
  const sourceManifest = readRootPackage(rootDir);
  const resolvedVersion = assertReleaseVersion(version ?? sourceManifest.version);
  const licensePath = path.join(rootDir, 'LICENSE');
  if (!fs.existsSync(licensePath)) {
    throw new Error(`Missing LICENSE at ${licensePath}`);
  }

  resetDir(outDir);
  const packagesRoot = path.join(outDir, 'packages');
  const extractRoot = path.join(outDir, '.extract');
  fs.mkdirSync(packagesRoot, { recursive: true });

  const stagedTargets = [];
  for (const target of targets) {
    const extractDir = path.join(extractRoot, target.label);
    const binaries = resolveTargetBinaries({
      binariesDir,
      target,
      version: resolvedVersion,
      extractDir,
    });
    const dirName = packageDirName(target.pkg);
    const pkgDir = path.join(packagesRoot, dirName);
    const binDir = path.join(pkgDir, 'bin');
    fs.mkdirSync(binDir, { recursive: true });

    const binarySummary = {};
    for (const [name, source] of Object.entries(binaries)) {
      const dest = path.join(binDir, name);
      fs.copyFileSync(source, dest);
      if (process.platform !== 'win32') {
        fs.chmodSync(dest, 0o755);
      }
      binarySummary[name] = {
        sha256: sha256File(dest),
        size: fs.statSync(dest).size,
      };
    }
    fs.copyFileSync(licensePath, path.join(pkgDir, 'LICENSE'));
    const manifest = buildPlatformManifest(target, resolvedVersion);
    fs.writeFileSync(
      path.join(pkgDir, 'package.json'),
      `${JSON.stringify(manifest, null, 2)}\n`,
      'utf-8',
    );
    stagedTargets.push({
      label: target.label,
      triple: target.triple,
      pkg: target.pkg,
      packageDir: path.posix.join('packages', dirName),
      tarball: tarballName(target, resolvedVersion),
      binaries: binarySummary,
    });
  }

  const rootManifest = buildRootManifest(sourceManifest, resolvedVersion, targets);
  const rootDirOut = path.join(outDir, 'root');
  fs.mkdirSync(rootDirOut, { recursive: true });
  fs.writeFileSync(
    path.join(rootDirOut, 'package.json'),
    `${JSON.stringify(rootManifest, null, 2)}\n`,
    'utf-8',
  );

  const summary = {
    schema: 1,
    version: resolvedVersion,
    rootManifest: 'root/package.json',
    optionalDependencies: rootManifest.optionalDependencies,
    targets: stagedTargets,
  };
  fs.writeFileSync(
    path.join(outDir, 'stage-manifest.json'),
    `${JSON.stringify(summary, null, 2)}\n`,
    'utf-8',
  );
  // The extracted copies are inputs to staging; do not ship them alongside
  // the publish tree.
  fs.rmSync(extractRoot, { recursive: true, force: true });
  return summary;
}

function parseArgs(argv) {
  const opts = { rootDir: DEFAULT_ROOT };
  for (let i = 0; i < argv.length; i += 1) {
    const arg = argv[i];
    const take = () => {
      const value = argv[i + 1];
      if (value === undefined) throw new Error(`Missing value for ${arg}`);
      i += 1;
      return value;
    };
    switch (arg) {
      case '--version':
        opts.version = take();
        break;
      case '--binaries-dir':
        opts.binariesDir = path.resolve(take());
        break;
      case '--out':
        opts.outDir = path.resolve(take());
        break;
      case '--root':
        opts.rootDir = path.resolve(take());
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
    console.error(`stage-npm-publish: ${err.message}`);
    process.exit(1);
  }
  if (opts.help) {
    console.log(
      'usage: node scripts/stage-npm-publish.mjs --binaries-dir <dir> --out <dir> [--version <v>] [--json]',
    );
    return;
  }
  if (!opts.binariesDir || !opts.outDir) {
    console.error('stage-npm-publish: --binaries-dir and --out are required');
    process.exit(1);
  }
  try {
    const summary = stageNpmPublish(opts);
    if (opts.json) {
      console.log(JSON.stringify(summary, null, 2));
    } else {
      console.log(`Staged ${summary.targets.length} platform packages at ${opts.outDir}`);
      console.log(`Root manifest: ${path.join(opts.outDir, summary.rootManifest)}`);
      console.log('Nothing was published; publish platform packages before the root package.');
    }
  } catch (err) {
    console.error(`stage-npm-publish: ${err.message}`);
    process.exit(1);
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === __filename) {
  main();
}
