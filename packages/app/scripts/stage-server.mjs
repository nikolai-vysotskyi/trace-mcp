#!/usr/bin/env node

/**
 * Stage the trace-mcp server into `packages/app/server-payload/`, which
 * electron-builder ships as `Contents/Resources/server/` (see `extraResources`
 * in electron-builder.yml).
 *
 * Why the app carries a copy of the server at all: someone who installs the
 * DMG never runs `npm install -g trace-mcp`, so nothing ever writes
 * `~/.trace-mcp/launcher.env`, the LaunchAgent, or the daemon itself. The app
 * has to install its own daemon on a machine with no Node on it (TRA-438). It
 * can: Electron *is* a Node runtime — `ELECTRON_RUN_AS_NODE=1` on our own
 * binary runs `dist/cli.js` with no Node installed anywhere.
 *
 * What lands in the payload:
 *   dist/*.js      — the tsup bundle. Every pure-JS dependency is already
 *                    inlined (tsup.config.ts sets `noExternal` to everything),
 *                    so the only packages the daemon resolves at runtime are
 *                    the native/wasm ones listed in NATIVE_EXTERNALS there.
 *   node_modules/  — exactly those packages and their transitive closure.
 *   hooks/         — launcher shims, read by `trace-mcp init`.
 *   package.json   — the server's own version, read by the CLI.
 *
 * Deliberately NOT included: `@huggingface/transformers`. It is an
 * optionalDependency for a reason — it drags onnxruntime-node and sharp for
 * local embeddings the desktop app already gets from Ollama
 * (packages/app/src/main/ollama-control.ts), and the server's code paths
 * already tolerate its absence. Also excluded: `*.map`, `*.d.ts`, README/
 * CHANGELOG docs, package test/debug directories, and — see `payloadFilter` —
 * the build-only and other-platform halves of the staged packages.
 *
 * `tree-sitter-wasm` is not staged at all any more: tsup.config.ts copies the
 * 33 supported grammars into `dist/grammars/` at build time and the bundle's
 * shim resolves them there (TRA-605 follow-up). Staging the package as well
 * was 53 MB of a second copy of the same wasm files; `PAYLOAD_GRAMMARS` is
 * still checked against `dist/grammars/` before packaging.
 *
 * Rust-staged payloads (WP-K): when a target-architecture Rust binary is
 * available, the full TS server payload remains the default. A slim payload is
 * opt-in (`slimRustPayload: true` / `TRACE_MCP_SLIM_RUST_PAYLOAD=1`) for
 * builds where the Rust engine is ready to cover indexing and serving:
 *   - `bin/trace-mcp(.exe)` — the Rust engine, staged once; the WP-K package
 *     layout links to it instead of duplicating the 61 MB binary;
 *   - `dist/cli.js` — a tiny bridge that execs the Rust engine for serve
 *     invocations (`serve`, `serve-http`, bare `--preset` forms, no args) and
 *     indexing commands (`index`, `index-file`, `add`, ...);
 *   - `dist/cli-ts.js` — the original TS CLI, kept for config-only commands
 *     (`init`, `clients`, `setup-hooks`) plus help/version, with only the
 *     three eager native packages it needs.
 * If no Rust binary is staged, slim was not requested, or
 * `TRACE_MCP_FULL_TS_PAYLOAD=1` is set, the full TS server payload is staged
 * exactly as before (TRA-438 fallback).
 *
 * Native modules ship as installed for Node, not rebuilt for Electron: all of
 * them are N-API, so the same `.node` loads under both ABIs.
 *
 * They are, however, per-architecture, and both macOS architectures are
 * packaged from a single electron-builder invocation so electron-updater gets
 * one `latest-mac.yml` listing both (TRA-437). Two mechanisms cover that: the
 * root `package.json` asks pnpm for both architectures of every platform
 * package (`pnpm.supportedArchitectures`) and the closure below picks the
 * target's; and `better-sqlite3` ships every platform's binary in its own
 * `prebuilds/` and resolves at runtime, so it needs nothing. `assertStagedArch`
 * then reads the `.node` headers, because getting this wrong is invisible until
 * someone on the other architecture opens the DMG.
 *
 * Wired to electron-builder's `beforePack` hook, never a separate CI step, so
 * a build cannot forget it.
 */

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { binaryName, targetByLabel } from '../../../scripts/rust-package-matrix.mjs';
import { TREE_SITTER_GRAMMARS } from '../../../scripts/tree-sitter-grammars.mjs';

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const APP_ROOT = path.resolve(__dirname, '..');
const REPO_ROOT = path.resolve(APP_ROOT, '..', '..');
const PAYLOAD = path.join(APP_ROOT, 'server-payload');

const RUST_BIN = 'trace-mcp';
const RUST_LAUNCHER_BIN = 'trace-mcp-launcher';

/**
 * Keep in sync with NATIVE_EXTERNALS in `tsup.config.ts`, minus
 * `@huggingface/transformers` (see header) and `tree-sitter-wasm` (whose kept
 * grammars now live in `dist/grammars/` and resolve through tsup's bundled
 * shim). `sqlite-vec` is not in that list — it is loaded as a sqlite extension
 * at runtime rather than bundled — so it is named here explicitly.
 */
export const PAYLOAD_ROOTS = [
  'better-sqlite3',
  '@parcel/watcher',
  'oxc-resolver',
  'web-tree-sitter',
  '@ast-grep/napi',
  '@vue/compiler-sfc',
  'sqlite-vec',
];

/**
 * Native packages the trimmed TS CLI bundle eagerly requires at module load
 * (`--version`, `init`, `clients`, `setup-hooks`, ...). Slim Rust-staged
 * payloads ship only this closure beside `dist/cli-ts.js`; the Rust engine
 * serves the daemon/MCP entrypoints.
 */
export const CLI_FALLBACK_ROOTS = ['better-sqlite3', 'web-tree-sitter', 'oxc-resolver'];

/**
 * The grammars the daemon can actually load: the values of `LANG_GRAMMARS` in
 * `src/parser/tree-sitter.ts` plus the lazily loaded `sql` parser. Kept in sync
 * with `TREE_SITTER_GRAMMARS` (tsup copies exactly that set into
 * `dist/grammars/`).
 *
 * `tree-sitter-wasm` ships 112 grammars and 133 MB of them, because a grammar
 * is one giant parse table (98% of each `.wasm` is its data section — there is
 * no debug info to strip and `wasm-opt` has nothing to chew on). The 80 we
 * never load are 92 MB, more than a third of the whole DMG, and systemverilog
 * alone is 21 MB. Kept honest from both ends: `stage-server.test.ts` fails if
 * `LANG_GRAMMARS` grows past this list, and `stageServer` below fails if
 * `dist/grammars/` is missing one of them.
 */
export const PAYLOAD_GRAMMARS = [...TREE_SITTER_GRAMMARS];

function resolvePackageDir(name, from) {
  let dir = from;
  for (;;) {
    const candidate = path.join(dir, 'node_modules', name);
    if (fs.existsSync(path.join(candidate, 'package.json'))) return candidate;
    const parent = path.dirname(dir);
    if (parent === dir) return null;
    dir = parent;
  }
}

// ── Rust engine payload embedding (WP-K) ────────────────────────────────
//
// The app ships its own server so a DMG-only machine needs no npm install.
// Once a Rust engine binary is staged for the target architecture it is
// embedded in both layouts the resolvers know:
//   1. `payload/bin/trace-mcp(.exe)` — stable direct path for the app runtime;
//   2. `payload/node_modules/@trace-mcp/cli-<label>/bin/trace-mcp(.exe)` plus
//      its package.json — the WP-K optional-package layout the npm launcher /
//      postinstall resolver already understands (`TRACE_MCP_RUST_CLI`).
//
// The second entry is a relative symlink to the first (hard link / copy only
// where the host cannot make file symlinks). Copying the 61 MB release binary
// twice made the unpacked app ~122 MB heavier for no benefit; Electron Builder's
// extraResources copy preserves symlinks, so one binary ships in the bundle.
//
// Missing binaries keep the existing TS-only payload (safe rollout) unless
// `requireRust` / TRACE_MCP_REQUIRE_RUST=1 asks to fail closed (release builds).

function detectHostLinuxLibc() {
  try {
    const report =
      typeof process.report?.getReport === 'function' ? process.report.getReport() : null;
    if (report?.header?.glibcVersionRuntime) return 'gnu';
    if (fs.existsSync('/etc/alpine-release')) return 'musl';
    if (
      fs.existsSync('/lib') &&
      fs.readdirSync('/lib').some((n) => String(n).startsWith('ld-musl'))
    ) {
      return 'musl';
    }
  } catch {
    /* default */
  }
  return 'gnu';
}

/** Matrix target for the app platform/architecture being packaged. */
export function rustTargetFor(targetOs, targetCpu, libc = detectHostLinuxLibc()) {
  if (targetOs === 'linux') {
    return targetByLabel(`linux-${targetCpu}-${libc === 'musl' ? 'musl' : 'gnu'}`);
  }
  return targetByLabel(`${targetOs}-${targetCpu}`);
}

function usableRustFile(file) {
  try {
    const stat = fs.lstatSync(file);
    return stat.isFile() && !stat.isSymbolicLink() && stat.size > 0;
  } catch {
    return false;
  }
}

function rustBinaryCandidates(target, opts = {}) {
  const repoRoot = opts.repoRoot ?? REPO_ROOT;
  const exe = target.exe ? '.exe' : '';
  // Release/staged name first; `trace` is the cargo [[bin]] name in trace-cli.
  const names = [`${RUST_BIN}${exe}`, `trace${exe}`];
  // TRACE_MCP_RUST_BIN is a host runtime/diagnostic override (launcher.rs), not
  // a per-target packaging input; honour only an explicit packaging override so
  // one host binary cannot be staged into the other architecture's slice.
  const explicit = opts.rustBin;
  if (explicit) {
    const resolved = path.resolve(explicit);
    if (usableRustFile(resolved)) return [resolved];
  }
  const dirs = [];
  const binariesDir = opts.rustBinariesDir ?? process.env.TRACE_MCP_RUST_BINARIES_DIR;
  if (binariesDir) {
    const base = path.resolve(binariesDir);
    dirs.push(path.join(base, target.label), path.join(base, target.label, 'bin'));
  }
  dirs.push(
    path.join(repoRoot, 'build', 'rust-binaries', target.label),
    path.join(repoRoot, 'build', 'rust-binaries', target.label, 'bin'),
    path.join(repoRoot, 'rust', 'target', target.triple, 'release'),
  );
  // Host build is safe only for the matching target (never embed the host
  // architecture into the other macOS slice).
  if (target.os === process.platform && target.cpu === process.arch) {
    dirs.push(path.join(repoRoot, 'rust', 'target', 'release'));
  }
  dirs.push(path.join(repoRoot, 'node_modules', '@trace-mcp', `cli-${target.label}`, 'bin'));
  const out = [];
  for (const dir of dirs) for (const name of names) out.push(path.join(dir, name));
  return out;
}

/** Locate the staged/release Rust CLI binary for one packaging target. */
export function findRustBinary({ targetOs, targetCpu, libc, ...opts } = {}) {
  const target = rustTargetFor(
    targetOs ?? opts.targetOs ?? process.platform,
    targetCpu ?? opts.targetCpu ?? opts.targetArch ?? process.arch,
    libc ?? opts.libc,
  );
  for (const candidate of rustBinaryCandidates(target, opts)) {
    if (usableRustFile(candidate)) return { path: candidate, target };
  }
  return { path: null, target };
}

function findRustLauncherBinary(target, opts, cliPath) {
  const exe = target.exe ? '.exe' : '';
  const name = `${RUST_LAUNCHER_BIN}${exe}`;
  const dirs = new Set();
  if (cliPath) dirs.add(path.dirname(cliPath));
  const binariesDir = opts.rustBinariesDir ?? process.env.TRACE_MCP_RUST_BINARIES_DIR;
  if (binariesDir) {
    const base = path.resolve(binariesDir);
    dirs.add(path.join(base, target.label));
    dirs.add(path.join(base, target.label, 'bin'));
  }
  const repoRoot = opts.repoRoot ?? REPO_ROOT;
  dirs.add(path.join(repoRoot, 'build', 'rust-binaries', target.label));
  dirs.add(path.join(repoRoot, 'rust', 'target', target.triple, 'release'));
  for (const dir of dirs) {
    const candidate = path.join(dir, name);
    if (usableRustFile(candidate)) return candidate;
  }
  return null;
}

function copyExecutable(src, dest, isWindows) {
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  fs.copyFileSync(src, dest);
  if (!isWindows) fs.chmodSync(dest, 0o755);
}

/**
 * Put a second layout entry at `dest` without storing a second copy of the
 * binary. A relative symlink survives Electron Builder's extraResources copy
 * (builder-util `copyDir` preserves symlinks) and stays valid because both
 * layouts keep their relative positions inside the payload. Windows file
 * symlinks need a privilege; fall back to a hard link (same-volume NTFS) and
 * only then a real copy so packaging never fails.
 */
function linkExecutable(src, dest) {
  fs.mkdirSync(path.dirname(dest), { recursive: true });
  // Symlink support depends on the host, not the target we are staging for:
  // a Windows host may deny file symlinks without Developer Mode, while a
  // macOS/Linux host can always create the relative link.
  if (process.platform !== 'win32') {
    fs.symlinkSync(path.relative(path.dirname(dest), src), dest, 'file');
    return 'symlink';
  }
  try {
    fs.linkSync(src, dest);
    return 'hardlink';
  } catch {
    fs.copyFileSync(src, dest);
    return 'copy';
  }
}

/**
 * Embed the target-architecture Rust engine into a staged server payload.
 * Returns `{ staged: false, reason }` when no binary exists unless
 * `requireRust` / TRACE_MCP_REQUIRE_RUST=1 asks to fail closed.
 */
export function stageRustBinary(
  payloadDir,
  { targetArch, targetOs, version, requireRust, ...opts } = {},
) {
  const cpu = targetArch ?? process.arch;
  const os = targetOs ?? process.platform;
  const { path: cliSrc, target } = findRustBinary({
    targetOs: os,
    targetCpu: cpu,
    libc: opts.libc,
    ...opts,
  });
  const required = requireRust === true || process.env.TRACE_MCP_REQUIRE_RUST === '1';
  if (!cliSrc) {
    const reason = `no Rust binary for ${target.label} — keeping TS server only`;
    if (required) {
      throw new Error(
        `${reason}; build the Rust workspace first or unset TRACE_MCP_REQUIRE_RUST (expected ${RUST_BIN} for ${target.triple})`,
      );
    }
    return { staged: false, label: target.label, reason };
  }
  const payloadBinDir = path.join(payloadDir, 'bin');
  const binName = binaryName(RUST_BIN, target);
  const launcherName = binaryName(RUST_LAUNCHER_BIN, target);
  const repoRoot = opts.repoRoot ?? REPO_ROOT;
  const resolvedVersion =
    version ??
    JSON.parse(fs.readFileSync(path.join(repoRoot, 'package.json'), 'utf-8')).version ??
    '0.0.0';
  const pkgDir = path.join(payloadDir, 'node_modules', '@trace-mcp', `cli-${target.label}`);
  const pkgBinDir = path.join(pkgDir, 'bin');
  const directCli = path.join(payloadBinDir, binName);
  const pkgCli = path.join(pkgBinDir, binName);
  copyExecutable(cliSrc, directCli, target.exe);
  const packageLayout = linkExecutable(directCli, pkgCli);

  const launcherSrc = findRustLauncherBinary(target, opts, cliSrc);
  if (launcherSrc) {
    copyExecutable(launcherSrc, path.join(payloadBinDir, launcherName), target.exe);
    linkExecutable(path.join(payloadBinDir, launcherName), path.join(pkgBinDir, launcherName));
  }
  const pkgManifest = {
    name: `@trace-mcp/cli-${target.label}`,
    version: resolvedVersion,
    license: 'MIT',
    os: [target.os],
    cpu: [target.cpu],
    ...(target.libc ? { libc: [target.libc] } : {}),
    files: [`bin/${binName}`, ...(launcherSrc ? [`bin/${launcherName}`] : [])],
  };
  fs.mkdirSync(pkgDir, { recursive: true });
  fs.writeFileSync(path.join(pkgDir, 'package.json'), `${JSON.stringify(pkgManifest, null, 2)}\n`);
  const license = path.join(repoRoot, 'LICENSE');
  if (fs.existsSync(license)) fs.copyFileSync(license, path.join(pkgDir, 'LICENSE'));

  return {
    staged: true,
    label: target.label,
    binName,
    version: resolvedVersion,
    directPath: path.relative(payloadDir, directCli).split(path.sep).join('/'),
    packagePath: path.join('node_modules', '@trace-mcp', `cli-${target.label}`)
      .split(path.sep)
      .join('/'),
    packageLayout,
    launcher: Boolean(launcherSrc),
    source: path.relative(repoRoot, cliSrc).split(path.sep).join('/'),
  };
}

/**
 * Does this manifest's `os`/`cpu` allow the architecture we are packaging for?
 *
 * The platform-specific halves of an N-API package (`@ast-grep/napi-darwin-x64`
 * and friends) declare exactly one each. The root `package.json` asks pnpm for
 * both macOS architectures (`pnpm.supportedArchitectures`), so both are on disk
 * and this is what decides which one ships.
 */
function matchesTarget(pkg, targetOs, targetCpu) {
  if (Array.isArray(pkg.os) && pkg.os.length > 0 && !pkg.os.includes(targetOs)) return false;
  if (Array.isArray(pkg.cpu) && pkg.cpu.length > 0 && !pkg.cpu.includes(targetCpu)) return false;
  return true;
}

/**
 * Transitive closure of `roots` over dependencies + optionalDependencies,
 * resolved against the already-installed tree so versions match the lockfile
 * exactly and nothing is fetched at build time.
 *
 * Optional dependencies are filtered by the TARGET architecture, not the host:
 * both macOS architectures are installed, and shipping the wrong one produces a
 * bundle whose daemon dies with ERR_DLOPEN_FAILED. A missing optional package
 * is not an error; a missing required one is.
 */
export function collectClosure(roots, from, opts = {}) {
  const resolve = opts.resolve ?? resolvePackageDir;
  const targetOs = opts.targetOs ?? process.platform;
  const targetCpu = opts.targetCpu ?? process.arch;
  const found = new Map(); // name -> real directory
  const missing = [];
  const visit = (name, base) => {
    if (found.has(name)) return;
    const dir = resolve(name, base);
    if (!dir) {
      missing.push(name);
      return;
    }
    const real = fs.realpathSync(dir);
    const pkg = JSON.parse(fs.readFileSync(path.join(real, 'package.json'), 'utf-8'));
    found.set(name, real);
    for (const dep of Object.keys(pkg.dependencies ?? {})) visit(dep, real);
    for (const dep of Object.keys(pkg.optionalDependencies ?? {})) {
      const optDir = resolve(dep, real);
      if (!optDir) continue;
      const optPkg = JSON.parse(fs.readFileSync(path.join(optDir, 'package.json'), 'utf-8'));
      if (matchesTarget(optPkg, targetOs, targetCpu)) visit(dep, real);
    }
  };
  for (const root of roots) visit(root, from);
  return { found, missing };
}

/**
 * Every package that carries native code must carry something loadable for the
 * architecture we are packaging for.
 *
 * Stated per directory rather than per file, because the two layouts differ:
 * `@ast-grep/napi` and friends ship one `.node` per architecture in separate
 * npm packages and the closure above picks one, while `better-sqlite3` ships
 * every platform's binary in `prebuilds/` and chooses at runtime. A directory
 * of `.node` files with none for the target is the failure both can produce,
 * and it is invisible until a user on that architecture opens the DMG.
 */
export function assertStagedArch(payloadDir, targetCpu, inspect = machOArch) {
  const bad = [];
  const walk = (dir) => {
    const entries = fs.readdirSync(dir, { withFileTypes: true });
    const natives = entries.filter((e) => e.isFile() && e.name.endsWith('.node'));
    if (natives.length > 0) {
      const arches = natives.map((e) => inspect(path.join(dir, e.name))).filter(Boolean);
      if (arches.length > 0 && !arches.includes(targetCpu)) {
        bad.push(`${dir} (has ${[...new Set(arches)].join(', ')})`);
      }
    }
    for (const e of entries) if (e.isDirectory()) walk(path.join(dir, e.name));
  };
  walk(payloadDir);
  if (bad.length > 0) {
    throw new Error(
      `staged native binaries carry nothing loadable on ${targetCpu}:\n  ${bad.join('\n  ')}`,
    );
  }
}

/** Read a Mach-O header's CPU type. Returns null for anything else (ELF, PE). */
function machOArch(file) {
  const fd = fs.openSync(file, 'r');
  try {
    const head = Buffer.alloc(8);
    fs.readSync(fd, head, 0, 8, 0);
    const magic = head.readUInt32LE(0);
    // 0xfeedfacf little-endian 64-bit Mach-O; the fat/universal magics and any
    // non-Mach-O format read as "not our problem".
    if (magic !== 0xfeedfacf) return null;
    const cpuType = head.readUInt32LE(4);
    if (cpuType === 0x0100000c) return 'arm64';
    if (cpuType === 0x01000007) return 'x64';
    return null;
  } finally {
    fs.closeSync(fd);
  }
}

/** Copy a tree, dereferencing symlinks (pnpm's store is all symlinks). */
function copyTree(src, dest, filter) {
  fs.cpSync(src, dest, { recursive: true, dereference: true, filter });
}

/**
 * What not to copy out of a staged package. Everything here exists to build,
 * debug or document the package, never to run it:
 *
 *   - `*.map`, `*.d.ts`, type build info — the same rule `dist/` already gets;
 *   - README/CHANGELOG/etc. docs and test/docs/example directories;
 *   - `better-sqlite3/deps` and `/src` — the sqlite3 amalgamation and the C++
 *     that node-gyp compiles into a `.node`. A staged payload always resolves
 *     a prebuilt one (`lib/binding.js` → `prebuilds/<platform>-<arch>.node`),
 *     so 9.9 MB of build inputs ride along for nothing.
 *   - `better-sqlite3/prebuilds` for other platforms — 14 MB of the 16 MB
 *     there. Unlike the `@ast-grep/napi-*` packages, which the closure already
 *     narrows by `os`/`cpu`, better-sqlite3 keeps all eight in one package and
 *     picks at runtime, so nothing else was cutting them.
 *   - `web-tree-sitter/debug/**` — a second 2 MB debug build of the runtime;
 *   - `@vue/compiler-sfc/dist/compiler-sfc.esm-browser.js` — the browser ESM
 *     entry; the server reaches the package through `createRequire` (CJS);
 *   - `node-addon-api` headers/tools — compile-time only, never loaded.
 *
 * `assertStagedArch` still runs over the result, so pruning to the wrong
 * prebuild fails the build rather than the user's first launch.
 */
function payloadFilter(name, pkgDir, targetOs, targetCpu) {
  return (src) => {
    const rel = path.relative(pkgDir, src);
    if (!rel) return true;
    const parts = rel.split(path.sep);
    const base = parts[parts.length - 1];
    if (base === '.DS_Store') return false;
    if (/\.(map|d\.ts|d\.mts|d\.cts|tsbuildinfo)$/.test(base)) return false;
    if (base.endsWith('.sigstore.json')) return false;
    if (/^(README|CHANGELOG|HISTORY|CONTRIBUTING)(\..*)?$/i.test(base)) return false;
    if (
      parts.some((part) =>
        ['__tests__', 'tests', 'test', 'docs', 'doc', 'examples', 'example', '.github'].includes(
          part,
        ),
      )
    ) {
      return false;
    }
    if (name === 'better-sqlite3') {
      if (parts[0] === 'deps' || parts[0] === 'src') return false;
      // `linuxmusl-x64.node` is a linux prebuild too, hence prefix not equality.
      if (parts[0] === 'prebuilds' && parts.length > 1) {
        return parts[1].startsWith(targetOs) && parts[1].endsWith(`-${targetCpu}.node`);
      }
    }
    if (name === 'web-tree-sitter' && parts[0] === 'debug') return false;
    if (name === '@vue/compiler-sfc' && base === 'compiler-sfc.esm-browser.js') return false;
    if (name === 'node-addon-api' && (base.endsWith('.h') || parts.includes('tools'))) return false;
    return true;
  };
}

/** Files under root `dist/` that never belong in the server payload. */
function distFilter(distDir) {
  return (src) => {
    const rel = path.relative(distDir, src);
    if (!rel) return true;
    const parts = rel.split(path.sep);
    const base = parts[parts.length - 1];
    if (base === '.DS_Store') return false;
    if (/\.(map|d\.ts)$/.test(base)) return false;
    if (base.endsWith('.sigstore.json')) return false;
    // `index.js` is the npm package's library entry, and tsup emits it as a
    // second self-contained bundle rather than a chunk shared with `cli.js`.
    // Nothing can reach it here: the payload is entered only through
    // `dist/cli.js` (daemon-install.ts) and the trimmed manifest below declares
    // no `main`. So it is ~11 MB of a duplicate server per DMG.
    if (parts.length === 1 && base === 'index.js') return false;
    // Queries (.scm) are not loaded by the server — only the wasm grammars via
    // getWasmPath; sigstore attestations are provenance metadata, not runtime.
    if (parts[0] === 'grammars' && base.endsWith('.scm')) return false;
    return true;
  };
}

/**
 * Slim Rust-staged payload's `dist/cli.js`: a tiny supervisor that hands
 * serve invocations (`serve`, `serve-http`, bare `--preset` forms, no args)
 * and indexing/CLI commands to the staged Rust engine, and keeps only the
 * trimmed TS CLI for config/daemon-control commands (`init`, `clients`,
 * `setup-hooks`, `daemon`) plus help/version. Routed commands never fall
 * through to TS in a slim payload: it has no `dist/grammars`, so TS indexing
 * would silently write empty symbol results into shared databases. When the
 * bridge delegates to TS it sets `TRACE_MCP_SLIM_PAYLOAD=1` so `init` skips
 * its upgrade reindex. The TS CLI is kept because the Rust CLI still marks
 * some app-used commands unported (e.g. `setup-hooks`, `daemon start`) and
 * daemon control needs the TS launchd bootout/kickstart path. On POSIX `process.execve` replaces this
 * process outright so no extra Node runtime stays alive as a parent; Electron
 * runtimes without execve fall back to a supervised spawn.
 */
export function rustBridgeSource() {
  return `#!/usr/bin/env node
// Generated by packages/app/scripts/stage-server.mjs.
// The desktop app always invokes server/dist/cli.js (daemon-install.ts). In a
// slim Rust-staged payload the server engine is server/bin/trace-mcp; this
// bridge hands serve/indexing commands to it and keeps the trimmed TS CLI for
// config-only commands.
import { spawn } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const DIST_DIR = path.dirname(fileURLToPath(import.meta.url));
const PAYLOAD_ROOT = path.resolve(DIST_DIR, '..');
const RUST_BIN = path.join(PAYLOAD_ROOT, 'bin', process.platform === 'win32' ? 'trace-mcp.exe' : 'trace-mcp');

// Config and daemon-control commands stay on the trimmed TS CLI (no
// indexing; the daemon it starts/serves ultimately runs Rust). Everything
// else, including index/index-file/add and any unknown command, goes to Rust
// so a slim payload without dist/grammars never runs a TS indexing path.
const TS_CLI_COMMANDS = new Set(['init', 'clients', 'setup-hooks', 'daemon']);
const TS_CLI_INFO = new Set(['--version', '-v', '--help', '-h', 'help']);

function rustServeArgs(args) {
  if (args.length === 0) return [];
  const first = args[0];
  if (first === 'serve' || first === 'serve-http') return args;
  if (first.startsWith('--preset=') && first.length > '--preset='.length) {
    // Bare --preset forms are default-serve invocations, but the Rust clap
    // definition only accepts --preset under the serve subcommand.
    return ['serve', ...args];
  }
  if (first === '--preset' && args.length === 2 && args[1] && !args[1].startsWith('-')) {
    return ['serve', ...args];
  }
  return null;
}

function shouldRunTs(args) {
  const first = args[0];
  if (!first) return false;
  if (TS_CLI_COMMANDS.has(first)) {
    // init --index would index through the grammar-less TS fallback.
    if (first === 'init' && args.includes('--index')) return false;
    return true;
  }
  return TS_CLI_INFO.has(first);
}

function forceTs() {
  if (process.env.TRACE_MCP_NO_RUST === '1') return true;
  const engine = (process.env.TRACE_MCP_ENGINE || process.env.TRACE_ENGINE || '').trim();
  return engine === 'ts';
}

function runTs() {
  // Marker read by the trimmed TS CLI: slim payloads have no dist/grammars, so
  // TS paths must not run local indexing (e.g. init's upgrade reindex).
  process.env.TRACE_MCP_SLIM_PAYLOAD = '1';
  return import('./cli-ts.js');
}

function unavailable(reason) {
  console.error('trace-mcp: bundled Rust engine unavailable (' + reason + ') and this slim app payload has no TS server fallback. Reinstall or update the trace-mcp app.');
  process.exit(1);
}

async function main() {
  const args = process.argv.slice(2);
  const serveArgs = rustServeArgs(args);
  if (!serveArgs && shouldRunTs(args)) {
    await runTs();
    return;
  }
  const rustArgs = serveArgs ?? args;
  if (forceTs()) {
    await unavailable('TRACE_MCP_ENGINE=ts / TRACE_MCP_NO_RUST=1');
    return;
  }
  let executable = false;
  try {
    fs.accessSync(RUST_BIN, fs.constants.X_OK);
    executable = fs.statSync(RUST_BIN).isFile();
  } catch {
    executable = false;
  }
  if (!executable) {
    await unavailable('not found or not executable at ' + RUST_BIN);
    return;
  }

  if (typeof process.execve === 'function' && process.platform !== 'win32') {
    // execve can emit an experimental warning on Node 22; keep logs clean.
    process.removeAllListeners('warning');
    process.on('warning', () => {});
    process.execve(RUST_BIN, [RUST_BIN, ...rustArgs], process.env);
  }

  const child = spawn(RUST_BIN, rustArgs, {
    stdio: 'inherit',
    env: process.env,
    windowsHide: true,
  });
  let settled = false;
  const signalHandlers = new Map();
  const removeSignalHandlers = () => {
    for (const [signal, handler] of signalHandlers) {
      process.removeListener(signal, handler);
    }
    signalHandlers.clear();
  };
  const fallback = (reason) => {
    if (settled) return;
    settled = true;
    removeSignalHandlers();
    console.error('trace-mcp: could not start bundled Rust engine: ' + reason);
    process.exit(1);
  };
  child.on('error', (err) => fallback(err.message));
  for (const signal of ['SIGINT', 'SIGTERM', 'SIGHUP']) {
    const handler = () => {
      try {
        child.kill(signal);
      } catch {
        /* child already gone */
      }
    };
    signalHandlers.set(signal, handler);
    process.on(signal, handler);
  }
  child.on('exit', (code, signal) => {
    if (settled) return;
    settled = true;
    removeSignalHandlers();
    if (signal) {
      // Exit numerically instead of re-raising: forwarded signal listeners
      // would re-enter here, and process.kill can throw on Windows.
      const signo = os.constants.signals[signal];
      process.exit(typeof signo === 'number' ? 128 + signo : 1);
    }
    process.exit(code ?? 0);
  });
}

main().catch((err) => {
  console.error('trace-mcp: ' + (err && err.stack ? err.stack : String(err)));
  process.exit(1);
});
`;
}

/**
 * Copy the trimmed TS CLI fallback used by slim Rust payloads: the original
 * bundle under a sibling name plus the bridge. No grammars, local/snapshot
 * backends, maps or declarations are needed for `clients`/`init`/`setup-hooks`.
 */
function stageSlimCli(payloadDir, distDir, repoRoot) {
  const distDest = path.join(payloadDir, 'dist');
  fs.mkdirSync(distDest, { recursive: true });
  const tsCli = path.join(distDest, 'cli-ts.js');
  fs.copyFileSync(path.join(distDir, 'cli.js'), tsCli);
  if (process.platform !== 'win32') fs.chmodSync(tsCli, 0o755);
  const bridge = path.join(distDest, 'cli.js');
  fs.writeFileSync(bridge, rustBridgeSource());
  if (process.platform !== 'win32') fs.chmodSync(bridge, 0o755);

  // Ensure the pinned Benchmark Lab fixtures ship in the payload (TRA-2298)
  const fixturesSrc = path.join(repoRoot, 'tests', 'recall-harness', 'fixtures');
  const fixturesDest = path.join(distDest, 'benchmark-lab', 'fixtures');
  if (fs.existsSync(fixturesSrc) && !fs.existsSync(fixturesDest)) {
    copyTree(fixturesSrc, fixturesDest);
  }
}

export function stageServer({
  targetArch,
  targetOs,
  rustBin,
  rustBinariesDir,
  requireRust,
  libc,
  fullTsPayload,
  slimRustPayload,
  repoRoot = REPO_ROOT,
  payloadDir = PAYLOAD,
} = {}) {
  const cpu = targetArch ?? process.arch;
  const os = targetOs ?? process.platform;

  const distDir = path.join(repoRoot, 'dist');
  if (!fs.existsSync(path.join(distDir, 'cli.js'))) {
    throw new Error(
      `${path.join(distDir, 'cli.js')} is missing — run \`pnpm run build\` at the repo root before packaging the app`,
    );
  }

  const rustLookup = findRustBinary({
    targetOs: os,
    targetCpu: cpu,
    libc,
    rustBin,
    rustBinariesDir,
    repoRoot,
  });
  const required = requireRust === true || process.env.TRACE_MCP_REQUIRE_RUST === '1';
  if (!rustLookup.path && required) {
    throw new Error(
      `no Rust binary for ${rustLookup.target.label} — keeping TS server only; build the Rust workspace first or unset TRACE_MCP_REQUIRE_RUST (expected ${RUST_BIN} for ${rustLookup.target.triple})`,
    );
  }
  const keepFullTs = fullTsPayload === true || process.env.TRACE_MCP_FULL_TS_PAYLOAD === '1';
  const wantSlim =
    slimRustPayload === true || process.env.TRACE_MCP_SLIM_RUST_PAYLOAD === '1';
  // Full TS stays the default even when Rust is staged: Rust serve-http and
  // stdio do not yet cover the desktop app's API/daemon surface. Slim is an
  // explicit opt-in for builds whose engine routes are ready to replace it.
  const slimRust = Boolean(rustLookup.path) && wantSlim && !keepFullTs;

  fs.rmSync(payloadDir, { recursive: true, force: true });
  fs.mkdirSync(payloadDir, { recursive: true });

  if (slimRust) {
    stageSlimCli(payloadDir, distDir, repoRoot);
  } else {
    copyTree(distDir, path.join(payloadDir, 'dist'), distFilter(distDir));

    // Ensure the pinned Benchmark Lab fixtures ship in the payload (TRA-2298)
    const fixturesSrc = path.join(repoRoot, 'tests', 'recall-harness', 'fixtures');
    const fixturesDest = path.join(payloadDir, 'dist', 'benchmark-lab', 'fixtures');
    if (fs.existsSync(fixturesSrc) && !fs.existsSync(fixturesDest)) {
      copyTree(fixturesSrc, fixturesDest);
    }
  }

  copyTree(path.join(repoRoot, 'hooks'), path.join(payloadDir, 'hooks'));

  // A trimmed manifest, not a copy of the root one. `type: module` is what
  // makes Node treat the ESM bundle in dist/ as ESM, and the CLI reads its own
  // version out of `version`; the rest of the root manifest is build-time
  // configuration that only confuses tooling that stumbles into the payload.
  const rootPkg = JSON.parse(fs.readFileSync(path.join(repoRoot, 'package.json'), 'utf-8'));
  fs.writeFileSync(
    path.join(payloadDir, 'package.json'),
    `${JSON.stringify(
      {
        name: rootPkg.name,
        version: rootPkg.version,
        type: rootPkg.type,
        bin: rootPkg.bin,
        engines: rootPkg.engines,
        private: true,
      },
      null,
      2,
    )}\n`,
  );

  // Read by src/updater.ts::isAppBundled. Without it the bundled daemon tries
  // to `npm install -g trace-mcp` over itself on every start — a copy npm
  // cannot reach, so it fails once per launch, forever.
  fs.writeFileSync(
    path.join(payloadDir, 'bundled-in-app'),
    'This copy of trace-mcp ships inside the desktop app. The app updates it.\n',
  );

  const closureRoots = slimRust ? CLI_FALLBACK_ROOTS : PAYLOAD_ROOTS;
  const { found, missing } = collectClosure(closureRoots, repoRoot, {
    targetOs: os,
    targetCpu: cpu,
  });
  if (missing.length > 0) {
    throw new Error(
      `native payload dependencies not installed: ${missing.join(', ')} — run \`pnpm install\` at the repo root`,
    );
  }
  for (const [name, dir] of found) {
    copyTree(
      dir,
      path.join(payloadDir, 'node_modules', name),
      payloadFilter(name, dir, os, cpu),
    );
  }

  if (!slimRust) {
    // A grammar the build stopped copying fails `Language.load` with an
    // empty-message Error that every plugin swallows into "0 symbols
    // extracted" (TRA-330). Catch it here rather than in the DMG.
    const grammarsDir = path.join(payloadDir, 'dist', 'grammars');
    const stagedGrammars = new Set(
      fs.existsSync(grammarsDir) ? fs.readdirSync(grammarsDir) : [],
    );
    const absent = PAYLOAD_GRAMMARS.filter(
      (g) =>
        !stagedGrammars.has(g) ||
        !fs.existsSync(path.join(grammarsDir, g, `tree-sitter-${g}.wasm`)),
    );
    if (absent.length > 0) {
      throw new Error(`dist/grammars is missing grammars: ${absent.join(', ')}`);
    }
  }

  const rust = stageRustBinary(payloadDir, {
    targetArch: cpu,
    targetOs: os,
    version: rootPkg.version,
    rustBin,
    rustBinariesDir,
    requireRust,
    libc,
    repoRoot,
  });

  if (os === 'darwin') assertStagedArch(payloadDir, cpu);

  const { version } = JSON.parse(fs.readFileSync(path.join(payloadDir, 'package.json'), 'utf-8'));
  const rustSummary = rust.staged
    ? `rust=${rust.label} (${rust.directPath})`
    : 'rust=fallback(ts)';
  const modeSummary = slimRust ? 'rust-slim' : rust.staged ? 'ts-full+rust' : 'ts-full';
  console.log(
    `[stage-server] staged trace-mcp ${version} (${modeSummary}) + ${found.size} packages + ${rustSummary} for ${os}-${cpu} → ${payloadDir}`,
  );
  return { version, packages: found.size, mode: slimRust ? 'rust' : 'ts', rust };
}

/**
 * electron-builder `beforePack` entry point. Called once per platform/arch
 * pack, which is what lets one invocation produce a correct payload for both
 * macOS architectures.
 */
export default function beforePack(context) {
  stageServer({
    targetArch: context?.arch === undefined ? undefined : archName(context.arch),
    targetOs: context?.electronPlatformName,
  });
}

/** electron-builder passes `Arch` enum values, not strings. */
function archName(arch) {
  // electron-builder's Arch enum: ia32=0, x64=1, armv7l=2, arm64=3, universal=4.
  return ['ia32', 'x64', 'armv7l', 'arm64', 'universal'][arch] ?? String(arch);
}

if (process.argv[1] && path.resolve(process.argv[1]) === fileURLToPath(import.meta.url)) {
  stageServer();
}
