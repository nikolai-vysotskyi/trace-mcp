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
 * already tolerate its absence. Also excluded: `*.map` and `*.d.ts`, which are
 * 60 MB of the 65 MB `dist/` and nothing reads at runtime, and — see
 * `payloadFilter` — the build-only and other-platform halves of the staged
 * packages, which are 119 MB of what the naive copy produced (TRA-605).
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

const __dirname = path.dirname(fileURLToPath(import.meta.url));
const APP_ROOT = path.resolve(__dirname, '..');
const REPO_ROOT = path.resolve(APP_ROOT, '..', '..');
const PAYLOAD = path.join(APP_ROOT, 'server-payload');

const RUST_BIN = 'trace-mcp';
const RUST_LAUNCHER_BIN = 'trace-mcp-launcher';

/**
 * Keep in sync with NATIVE_EXTERNALS in `tsup.config.ts`, minus
 * `@huggingface/transformers` (see header). `sqlite-vec` is not in that list —
 * it is loaded as a sqlite extension at runtime rather than bundled — so it is
 * named here explicitly.
 */
export const PAYLOAD_ROOTS = [
  'better-sqlite3',
  '@parcel/watcher',
  'oxc-resolver',
  'web-tree-sitter',
  'tree-sitter-wasm',
  '@ast-grep/napi',
  '@vue/compiler-sfc',
  'sqlite-vec',
];

/**
 * The grammars the daemon can actually load: the values of `LANG_GRAMMARS` in
 * `src/parser/tree-sitter.ts`, which is the only thing `getParser` ever asks
 * `getWasmPath` for.
 *
 * `tree-sitter-wasm` ships 112 grammars and 133 MB of them, because a grammar
 * is one giant parse table (98% of each `.wasm` is its data section — there is
 * no debug info to strip and `wasm-opt` has nothing to chew on). The 80 we
 * never load are 92 MB, more than a third of the whole DMG, and systemverilog
 * alone is 21 MB. Kept honest from both ends: `stage-server.test.ts` fails if
 * `LANG_GRAMMARS` grows past this list, and `stageServer` below fails if the
 * package stops shipping one of them.
 */
export const PAYLOAD_GRAMMARS = [
  'bash',
  'c',
  'c_sharp',
  'cpp',
  'css',
  'dart',
  'elisp',
  'elixir',
  'elm',
  'embedded_template',
  'go',
  'html',
  'java',
  'javascript',
  'json',
  'kotlin',
  'lua',
  'objc',
  'ocaml',
  'php',
  'python',
  'ruby',
  'rust',
  'scala',
  'solidity',
  'swift',
  'toml',
  'tsx',
  'typescript',
  'vue',
  'yaml',
  'zig',
];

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
// embedded twice, on purpose:
//   1. `payload/bin/trace-mcp(.exe)` — stable direct path for the app runtime;
//   2. `payload/node_modules/@trace-mcp/cli-<label>/bin/trace-mcp(.exe)` plus
//      its package.json — the WP-K optional-package layout the npm launcher /
//      postinstall resolver already understands (`TRACE_MCP_RUST_CLI`).
//
// Missing binaries keep the existing TS-only payload (safe rollout). Release
// builds set TRACE_MCP_REQUIRE_RUST=1 so a broken build fails loudly instead
// of silently shipping without Rust.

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
  const resolvedVersion =
    version ??
    JSON.parse(fs.readFileSync(path.join(REPO_ROOT, 'package.json'), 'utf-8')).version ??
    '0.0.0';
  const pkgDir = path.join(payloadDir, 'node_modules', '@trace-mcp', `cli-${target.label}`);
  const pkgBinDir = path.join(pkgDir, 'bin');
  const directCli = path.join(payloadBinDir, binName);
  const pkgCli = path.join(pkgBinDir, binName);
  copyExecutable(cliSrc, directCli, target.exe);
  copyExecutable(cliSrc, pkgCli, target.exe);

  const launcherSrc = findRustLauncherBinary(target, opts, cliSrc);
  if (launcherSrc) {
    copyExecutable(launcherSrc, path.join(payloadBinDir, launcherName), target.exe);
    copyExecutable(launcherSrc, path.join(pkgBinDir, launcherName), target.exe);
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
  const license = path.join(REPO_ROOT, 'LICENSE');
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
    launcher: Boolean(launcherSrc),
    source: path.relative(REPO_ROOT, cliSrc).split(path.sep).join('/'),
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
 * What not to copy out of a staged package. Everything here exists to build or
 * debug the package, never to run it, and together it is 119 MB of the 214 MB
 * payload:
 *
 *   - `*.map` — the same rule `dist/` already gets; 2.6 MB in web-tree-sitter.
 *   - `better-sqlite3/deps` and `/src` — the sqlite3 amalgamation and the C++
 *     that node-gyp compiles into a `.node`. A staged payload always resolves
 *     a prebuilt one (`lib/binding.js` → `prebuilds/<platform>-<arch>.node`),
 *     so 9.9 MB of build inputs ride along for nothing.
 *   - `better-sqlite3/prebuilds` for other platforms — 14 MB of the 16 MB
 *     there. Unlike the `@ast-grep/napi-*` packages, which the closure already
 *     narrows by `os`/`cpu`, better-sqlite3 keeps all eight in one package and
 *     picks at runtime, so nothing else was cutting them.
 *   - `tree-sitter-wasm/out/<grammar>` outside PAYLOAD_GRAMMARS — 92 MB.
 *
 * `assertStagedArch` still runs over the result, so pruning to the wrong
 * prebuild fails the build rather than the user's first launch.
 */
function payloadFilter(name, pkgDir, targetOs, targetCpu) {
  const grammars = new Set(PAYLOAD_GRAMMARS);
  return (src) => {
    if (src.endsWith('.map')) return false;
    const parts = path.relative(pkgDir, src).split(path.sep);
    if (name === 'better-sqlite3') {
      if (parts[0] === 'deps' || parts[0] === 'src') return false;
      // `linuxmusl-x64.node` is a linux prebuild too, hence prefix not equality.
      if (parts[0] === 'prebuilds' && parts.length > 1) {
        return parts[1].startsWith(targetOs) && parts[1].endsWith(`-${targetCpu}.node`);
      }
    }
    if (name === 'tree-sitter-wasm' && parts[0] === 'out' && parts.length > 1) {
      return grammars.has(parts[1]);
    }
    return true;
  };
}

export function stageServer({
  targetArch,
  targetOs,
  rustBin,
  rustBinariesDir,
  requireRust,
  libc,
} = {}) {
  const cpu = targetArch ?? process.arch;
  const os = targetOs ?? process.platform;

  const distDir = path.join(REPO_ROOT, 'dist');
  if (!fs.existsSync(path.join(distDir, 'cli.js'))) {
    throw new Error(
      `${path.join(distDir, 'cli.js')} is missing — run \`pnpm run build\` at the repo root before packaging the app`,
    );
  }

  fs.rmSync(PAYLOAD, { recursive: true, force: true });
  fs.mkdirSync(PAYLOAD, { recursive: true });

  // `index.js` is the npm package's library entry, and tsup emits it as a
  // second self-contained bundle rather than a chunk shared with `cli.js`.
  // Nothing can reach it here: the payload is entered only through
  // `dist/cli.js` (daemon-install.ts) and the trimmed manifest below declares
  // no `main`. So it is 10.3 MB of a duplicate server per DMG.
  copyTree(distDir, path.join(PAYLOAD, 'dist'), (src) => {
    const base = path.basename(src);
    return !base.endsWith('.map') && !base.endsWith('.d.ts') && base !== 'index.js';
  });

  // Ensure the pinned Benchmark Lab fixtures ship in the payload (TRA-2298)
  const fixturesSrc = path.join(REPO_ROOT, 'tests', 'recall-harness', 'fixtures');
  const fixturesDest = path.join(PAYLOAD, 'dist', 'benchmark-lab', 'fixtures');
  if (fs.existsSync(fixturesSrc) && !fs.existsSync(fixturesDest)) {
    copyTree(fixturesSrc, fixturesDest);
  }

  copyTree(path.join(REPO_ROOT, 'hooks'), path.join(PAYLOAD, 'hooks'));

  // A trimmed manifest, not a copy of the root one. `type: module` is what
  // makes Node treat the ESM bundle in dist/ as ESM, and the CLI reads its own
  // version out of `version`; the rest of the root manifest is build-time
  // configuration that only confuses tooling that stumbles into the payload.
  const rootPkg = JSON.parse(fs.readFileSync(path.join(REPO_ROOT, 'package.json'), 'utf-8'));
  fs.writeFileSync(
    path.join(PAYLOAD, 'package.json'),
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
    path.join(PAYLOAD, 'bundled-in-app'),
    'This copy of trace-mcp ships inside the desktop app. The app updates it.\n',
  );

  const { found, missing } = collectClosure(PAYLOAD_ROOTS, REPO_ROOT, {
    targetOs: os,
    targetCpu: cpu,
  });
  if (missing.length > 0) {
    throw new Error(
      `native payload dependencies not installed: ${missing.join(', ')} — run \`pnpm install\` at the repo root`,
    );
  }
  for (const [name, dir] of found) {
    copyTree(dir, path.join(PAYLOAD, 'node_modules', name), payloadFilter(name, dir, os, cpu));
  }

  // A grammar the package stopped shipping fails `Language.load` with an
  // empty-message Error that every plugin swallows into "0 symbols extracted"
  // (TRA-330). Catch it here rather than in the DMG.
  const stagedGrammars = new Set(
    fs.readdirSync(path.join(PAYLOAD, 'node_modules', 'tree-sitter-wasm', 'out')),
  );
  const absent = PAYLOAD_GRAMMARS.filter((g) => !stagedGrammars.has(g));
  if (absent.length > 0) {
    throw new Error(`tree-sitter-wasm ships no grammar for: ${absent.join(', ')}`);
  }

  const rust = stageRustBinary(PAYLOAD, {
    targetArch: cpu,
    targetOs: os,
    version: rootPkg.version,
    rustBin,
    rustBinariesDir,
    requireRust,
    libc,
  });

  if (os === 'darwin') assertStagedArch(PAYLOAD, cpu);

  const { version } = JSON.parse(fs.readFileSync(path.join(PAYLOAD, 'package.json'), 'utf-8'));
  const rustSummary = rust.staged
    ? `rust=${rust.label} (${rust.directPath})`
    : 'rust=fallback(ts)';
  console.log(
    `[stage-server] staged trace-mcp ${version} + ${found.size} packages + ${rustSummary} for ${os}-${cpu} → ${PAYLOAD}`,
  );
  return { version, packages: found.size, rust };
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
