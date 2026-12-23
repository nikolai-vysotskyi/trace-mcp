/* The server payload the app ships (TRA-438). Two things it must never do:
   collect a dependency it cannot find, and stage native binaries built for one
   architecture into a bundle for another — that produces a DMG that looks fine
   and whose daemon dies with ERR_DLOPEN_FAILED on first launch. */

import { execFileSync, spawnSync } from 'node:child_process';
import fs, { existsSync, readFileSync } from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';

/* Dynamic, not a static import: the main process compiles as CommonJS
   (tsconfig.main.json, `module: Node16`) and cannot `require` an ES module. */
const stageServer = () => import('../../../scripts/stage-server.mjs');

describe('assertStagedArch', () => {
  /* A payload shaped like the real one: one package with a single
     architecture's binary, one that ships every platform's and picks at
     runtime (better-sqlite3's `prebuilds/` layout). */
  function payload(layout: Record<string, string[]>): string {
    const dir = fs.mkdtempSync(path.join(os.tmpdir(), 'tm-arch-'));
    for (const [sub, files] of Object.entries(layout)) {
      fs.mkdirSync(path.join(dir, sub), { recursive: true });
      for (const f of files) fs.writeFileSync(path.join(dir, sub, f), '');
    }
    return dir;
  }
  const inspect = (f: string) => (f.includes('x64') ? 'x64' : f.includes('arm64') ? 'arm64' : null);

  it('passes when every native directory covers the target', async () => {
    const { assertStagedArch } = await stageServer();
    const dir = payload({
      'napi-darwin-x64': ['binding.x64.node'],
      'better-sqlite3/prebuilds': ['darwin-x64.node', 'darwin-arm64.node'],
    });
    expect(() => assertStagedArch(dir, 'x64', inspect)).not.toThrow();
  });

  it('refuses a payload whose natives are all the other architecture', async () => {
    const { assertStagedArch } = await stageServer();
    const dir = payload({ 'napi-darwin-arm64': ['binding.arm64.node'] });
    expect(() => assertStagedArch(dir, 'x64', inspect)).toThrow(/nothing loadable on x64/);
  });
});

describe('PAYLOAD_ROOTS', () => {
  it('covers every dependency tsup leaves external except bundled grammars', async () => {
    const { PAYLOAD_ROOTS } = await stageServer();
    // vitest runs with packages/app as its root.
    const tsup = readFileSync(path.resolve(process.cwd(), '../../tsup.config.ts'), 'utf-8');
    const block = (tsup.match(/const NATIVE_EXTERNALS = \[([\s\S]*?)\];/)?.[1] ?? '')
      // Comments inside the array explain why each entry is external and may
      // contain apostrophes; strip them so only real entries are matched.
      .replace(/\/\*[\s\S]*?\*\//g, '')
      .replace(/\/\/.*$/gm, '');
    const externals = [...block.matchAll(/'([^']+)'/g)].map((m) => m[1]);
    expect(externals.length).toBeGreaterThan(0);
    for (const name of externals) {
      // @huggingface/transformers is excluded on purpose — see the header of
      // scripts/stage-server.mjs. tree-sitter-wasm is no longer staged as a
      // package: its grammars live in dist/grammars and resolve via the
      // bundled tsup shim, so copying it was a second 53 MB copy.
      if (name === '@huggingface/transformers' || name === 'tree-sitter-wasm') continue;
      expect(PAYLOAD_ROOTS).toContain(name);
    }
    expect(PAYLOAD_ROOTS).not.toContain('tree-sitter-wasm');
  });
});

describe('PAYLOAD_GRAMMARS', () => {
  it('covers every grammar getParser can ask for', async () => {
    const { PAYLOAD_GRAMMARS } = await stageServer();
    // vitest runs with packages/app as its root, as above.
    const src = readFileSync(path.resolve(process.cwd(), '../../src/parser/tree-sitter.ts'), 'utf-8');
    const block =
      src.match(/LANG_GRAMMARS: Record<string, SupportedLanguage> = \{([\s\S]*?)\n\};/)?.[1] ?? '';
    const grammars = [...block.matchAll(/:\s*'([^']+)',/g)].map((m) => m[1]);
    expect(grammars.length).toBeGreaterThan(0);
    // Every line of the map must have yielded a grammar, or this test passes
    // by matching nothing while the payload silently loses a language.
    expect(grammars.length).toBe(block.trim().split('\n').length);
    for (const grammar of grammars) {
      // Missing here means the DMG ships no parse table for that language and
      // every file in it indexes as zero symbols — silently.
      expect(PAYLOAD_GRAMMARS).toContain(grammar);
    }
  });
});

describe('stageRustBinary', () => {
  it('embeds the target Rust binary in the direct and WP-K package layouts', async () => {
    const { stageRustBinary } = await stageServer();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tm-rust-'));
    try {
      const src = path.join(root, 'trace-mcp-darwin-arm64');
      fs.writeFileSync(src, 'rust-engine-bytes');
      if (process.platform !== 'win32') fs.chmodSync(src, 0o755);
      const payload = path.join(root, 'payload');
      fs.mkdirSync(payload, { recursive: true });
      const result = stageRustBinary(payload, {
        targetOs: 'darwin',
        targetArch: 'arm64',
        version: '9.9.9-test',
        rustBin: src,
        repoRoot: root,
      });
      expect(result.staged).toBe(true);
      if (!result.staged) return;
      expect(result.label).toBe('darwin-arm64');
      expect(result.directPath).toBe('bin/trace-mcp');
      expect(result.packagePath).toBe('node_modules/@trace-mcp/cli-darwin-arm64');

      const direct = path.join(payload, 'bin', 'trace-mcp');
      const packaged = path.join(
        payload,
        'node_modules',
        '@trace-mcp',
        'cli-darwin-arm64',
        'bin',
        'trace-mcp',
      );
      expect(readFileSync(direct, 'utf8')).toBe('rust-engine-bytes');
      expect(readFileSync(packaged, 'utf8')).toBe('rust-engine-bytes');
      if (process.platform !== 'win32') {
        expect(fs.statSync(direct).mode & 0o111).not.toBe(0);
        // The second WP-K layout links to the one staged binary instead of
        // storing a second ~61 MB copy.
        expect(result.packageLayout).toBe('symlink');
        expect(fs.lstatSync(packaged).isSymbolicLink()).toBe(true);
        expect(fs.realpathSync(packaged)).toBe(fs.realpathSync(direct));
      }
      const manifest = JSON.parse(
        readFileSync(
          path.join(payload, 'node_modules', '@trace-mcp', 'cli-darwin-arm64', 'package.json'),
          'utf8',
        ),
      );
      expect(manifest.name).toBe('@trace-mcp/cli-darwin-arm64');
      expect(manifest.version).toBe('9.9.9-test');
      expect(manifest.os).toEqual(['darwin']);
      expect(manifest.cpu).toEqual(['arm64']);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('stages the native trace-mcp-launcher beside the engine when the binary is present', async () => {
    const { stageRustBinary } = await stageServer();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tm-rust-'));
    try {
      const src = path.join(root, 'trace-mcp-darwin-arm64');
      const launcherSrc = path.join(root, 'trace-mcp-launcher');
      fs.writeFileSync(src, 'rust-engine-bytes');
      fs.writeFileSync(launcherSrc, 'native-launcher-bytes');
      if (process.platform !== 'win32') {
        fs.chmodSync(src, 0o755);
        fs.chmodSync(launcherSrc, 0o755);
      }
      const payload = path.join(root, 'payload');
      fs.mkdirSync(payload, { recursive: true });
      const result = stageRustBinary(payload, {
        targetOs: 'darwin',
        targetArch: 'arm64',
        version: '9.9.9-test',
        rustBin: src,
        rustBinariesDir: root,
        repoRoot: root,
      });
      expect(result.staged).toBe(true);
      const directLauncher = path.join(payload, 'bin', 'trace-mcp-launcher');
      const pkgDir = path.join(payload, 'node_modules', '@trace-mcp', 'cli-darwin-arm64');
      const pkgLauncher = path.join(pkgDir, 'bin', 'trace-mcp-launcher');
      expect(readFileSync(directLauncher, 'utf8')).toBe('native-launcher-bytes');
      expect(readFileSync(pkgLauncher, 'utf8')).toBe('native-launcher-bytes');
      if (process.platform !== 'win32') {
        expect(fs.statSync(directLauncher).mode & 0o111).not.toBe(0);
        expect(fs.lstatSync(pkgLauncher).isSymbolicLink()).toBe(true);
      }
      const manifest = JSON.parse(readFileSync(path.join(pkgDir, 'package.json'), 'utf8'));
      expect(manifest.files).toEqual(['bin/trace-mcp', 'bin/trace-mcp-launcher']);

      // Without a launcher build, the package manifest lists only the engine.
      const noLauncherRoot = path.join(root, 'no-launcher');
      fs.mkdirSync(noLauncherRoot, { recursive: true });
      const engineOnly = path.join(noLauncherRoot, 'trace-mcp');
      fs.writeFileSync(engineOnly, 'rust-engine-bytes');
      if (process.platform !== 'win32') fs.chmodSync(engineOnly, 0o755);
      const noLauncherPayload = path.join(root, 'payload-no-launcher');
      fs.mkdirSync(noLauncherPayload, { recursive: true });
      stageRustBinary(noLauncherPayload, {
        targetOs: 'darwin',
        targetArch: 'arm64',
        version: '9.9.9-test',
        rustBin: engineOnly,
        rustBinariesDir: path.join(root, 'absent'),
        repoRoot: noLauncherRoot,
      });
      const manifestNoLauncher = JSON.parse(
        readFileSync(
          path.join(
            noLauncherPayload,
            'node_modules',
            '@trace-mcp',
            'cli-darwin-arm64',
            'package.json',
          ),
          'utf8',
        ),
      );
      expect(manifestNoLauncher.files).toEqual(['bin/trace-mcp']);
      expect(fs.existsSync(path.join(noLauncherPayload, 'bin', 'trace-mcp-launcher'))).toBe(false);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('finds staged binaries under a rustBinariesDir and falls back safely when absent', async () => {
    const { stageRustBinary } = await stageServer();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tm-rust-'));
    try {
      const binaries = path.join(root, 'binaries');
      const labelDir = path.join(binaries, 'win32-x64');
      fs.mkdirSync(labelDir, { recursive: true });
      fs.writeFileSync(path.join(labelDir, 'trace-mcp.exe'), 'win-engine');
      const payload = path.join(root, 'payload');
      fs.mkdirSync(payload, { recursive: true });
      const staged = stageRustBinary(payload, {
        targetOs: 'win32',
        targetArch: 'x64',
        version: '9.9.9-test',
        rustBinariesDir: binaries,
        repoRoot: root,
      });
      expect(staged.staged).toBe(true);
      if (staged.staged) {
        expect(readFileSync(path.join(payload, 'bin', 'trace-mcp.exe'), 'utf8')).toBe(
          'win-engine',
        );
      }

      const emptyPayload = path.join(root, 'empty-payload');
      fs.mkdirSync(emptyPayload, { recursive: true });
      const fallback = stageRustBinary(emptyPayload, {
        targetOs: 'win32',
        targetArch: 'x64',
        version: '9.9.9-test',
        rustBinariesDir: path.join(root, 'missing'),
        repoRoot: root,
      });
      expect(fallback.staged).toBe(false);
      expect(() =>
        stageRustBinary(emptyPayload, {
          targetOs: 'win32',
          targetArch: 'x64',
          version: '9.9.9-test',
          rustBinariesDir: path.join(root, 'missing'),
          repoRoot: root,
          requireRust: true,
        }),
      ).toThrow(/no Rust binary for win32-x64/);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('ignores the ambient host runtime TRACE_MCP_RUST_BIN override', async () => {
    const { stageRustBinary } = await stageServer();
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tm-rust-'));
    const previous = process.env.TRACE_MCP_RUST_BIN;
    try {
      const hostBinary = path.join(root, 'host-trace');
      fs.writeFileSync(hostBinary, 'host-arm-binary');
      if (process.platform !== 'win32') fs.chmodSync(hostBinary, 0o755);
      process.env.TRACE_MCP_RUST_BIN = hostBinary;
      const payload = path.join(root, 'payload');
      fs.mkdirSync(payload, { recursive: true });
      const result = stageRustBinary(payload, {
        targetOs: 'darwin',
        targetArch: 'x64',
        version: '9.9.9-test',
        rustBinariesDir: path.join(root, 'missing'),
        repoRoot: root,
      });
      expect(result.staged).toBe(false);
    } finally {
      if (previous === undefined) delete process.env.TRACE_MCP_RUST_BIN;
      else process.env.TRACE_MCP_RUST_BIN = previous;
      fs.rmSync(root, { recursive: true, force: true });
    }
  });
});

describe('collectClosure', () => {
  it('reports a required dependency it cannot resolve instead of staging a hole', async () => {
    const { collectClosure } = await stageServer();
    const { found, missing } = collectClosure(['definitely-not-a-real-package'], process.cwd(), {
      resolve: () => null,
    });
    expect(found.size).toBe(0);
    expect(missing).toEqual(['definitely-not-a-real-package']);
  });

  /* CI's app job installs only `packages/app`, so the server's own
     node_modules is not there to walk. The closure over the real tree is worth
     asserting where it exists — locally, and in the release job that actually
     stages the payload — and is not worth faking where it does not. */
  const repoRoot = path.resolve(process.cwd(), '../..');
  const rootInstalled = existsSync(path.join(repoRoot, 'node_modules', '@ast-grep', 'napi'));

  it.runIf(rootInstalled)('picks the target architecture out of the real tree', async () => {
    const { collectClosure } = await stageServer();
    // `pnpm.supportedArchitectures` installs both; exactly one must ship, or
    // the DMG for that architecture carries a binary it cannot load.
    const x64 = collectClosure(['@ast-grep/napi'], repoRoot, {
      targetOs: 'darwin',
      targetCpu: 'x64',
    });
    expect(x64.missing).toEqual([]);
    expect(x64.found.has('@ast-grep/napi-darwin-x64')).toBe(true);
    expect(x64.found.has('@ast-grep/napi-darwin-arm64')).toBe(false);

    const arm64 = collectClosure(['@ast-grep/napi'], repoRoot, {
      targetOs: 'darwin',
      targetCpu: 'arm64',
    });
    expect(arm64.found.has('@ast-grep/napi-darwin-arm64')).toBe(true);
    expect(arm64.found.has('@ast-grep/napi-darwin-x64')).toBe(false);
  });
});

describe('stageServer payload modes', () => {
  const tempDirs: string[] = [];
  afterEach(() => {
    for (const dir of tempDirs.splice(0)) fs.rmSync(dir, { recursive: true, force: true });
  });

  function addPackage(
    root: string,
    name: string,
    manifest: Record<string, unknown> = {},
    files: Record<string, string> = {},
  ) {
    const dir = path.join(root, 'node_modules', name);
    fs.mkdirSync(dir, { recursive: true });
    fs.writeFileSync(
      path.join(dir, 'package.json'),
      JSON.stringify({ name, version: '1.0.0', ...manifest }),
    );
    for (const [rel, content] of Object.entries(files)) {
      const file = path.join(dir, rel);
      fs.mkdirSync(path.dirname(file), { recursive: true });
      fs.writeFileSync(file, content);
    }
  }

  function write(root: string, rel: string, content: string) {
    const file = path.join(root, rel);
    fs.mkdirSync(path.dirname(file), { recursive: true });
    fs.writeFileSync(file, content);
  }

  function fixture(grammars: string[]) {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'tm-stage-fixture-'));
    tempDirs.push(root);

    write(root, 'package.json', JSON.stringify({
      name: 'trace-mcp',
      version: '9.9.9-test',
      type: 'module',
      bin: { trace: 'dist/cli.js' },
      engines: { node: '>=22.0.0' },
    }));
    write(root, 'LICENSE', 'MIT\n');
    write(root, 'hooks/trace-mcp-launcher.sh', '#!/bin/bash\n');
    write(root, 'tests/recall-harness/fixtures/01.json', '{}');
    write(root, 'dist/cli.js', "console.log('TS_CLI:' + process.argv.slice(2).join(' '));\n");
    write(root, 'dist/index.js', '// duplicate library entry\n');
    write(root, 'dist/cli.js.map', '{}');
    write(root, 'dist/cli.d.ts', 'export {};');
    write(root, 'dist/local-backend.js', '// full-ts-only server fallback\n');
    for (const grammar of grammars) {
      write(root, `dist/grammars/${grammar}/tree-sitter-${grammar}.wasm`, 'wasm');
    }
    write(root, 'dist/grammars/bash/highlights.scm', '(identifier) @id');
    write(root, 'dist/grammars/bash/tree-sitter-bash.wasm.sigstore.json', '{}');

    addPackage(root, 'better-sqlite3', { dependencies: { 'node-addon-api': '^1' } }, {
      'lib/index.js': 'module.exports = 1;',
      'prebuilds/darwin-arm64.node': 'native',
      'prebuilds/linux-x64.node': 'native',
      'deps/sqlite3.c': 'big',
      'src/binding.cpp': 'big',
      'test/basic.js': 'test',
      'README.md': 'docs',
      'types.d.ts': 'types',
    });
    addPackage(root, 'node-addon-api', {}, {
      'napi.h': 'header',
      'tools/tool.js': 'tool',
      'index.js': 'module.exports = 1;',
    });
    addPackage(root, 'web-tree-sitter', {}, {
      'web-tree-sitter.cjs': 'module.exports = 1;',
      'web-tree-sitter.wasm': 'runtime',
      'debug/web-tree-sitter.wasm': 'debug',
      'README.md': 'docs',
      'web-tree-sitter.d.ts': 'types',
    });
    addPackage(root, 'oxc-resolver', {
      optionalDependencies: {
        '@oxc-resolver/binding-darwin-arm64': '1',
        '@oxc-resolver/binding-linux-x64-gnu': '1',
      },
    }, { 'index.js': 'module.exports = 1;', 'README.md': 'docs' });
    addPackage(root, '@oxc-resolver/binding-darwin-arm64', { os: ['darwin'], cpu: ['arm64'] }, {
      'resolver.darwin-arm64.node': 'native',
      'README.md': 'docs',
    });
    addPackage(root, '@oxc-resolver/binding-linux-x64-gnu', { os: ['linux'], cpu: ['x64'] }, {
      'resolver.linux-x64.node': 'native',
    });
    addPackage(root, '@parcel/watcher', {
      optionalDependencies: { '@parcel/watcher-darwin-arm64': '1' },
    }, { 'index.js': 'module.exports = 1;' });
    addPackage(root, '@parcel/watcher-darwin-arm64', { os: ['darwin'], cpu: ['arm64'] }, {
      'watcher.node': 'native',
    });
    addPackage(root, '@ast-grep/napi', {
      optionalDependencies: { '@ast-grep/napi-darwin-arm64': '1' },
    }, { 'index.js': 'module.exports = 1;' });
    addPackage(root, '@ast-grep/napi-darwin-arm64', { os: ['darwin'], cpu: ['arm64'] }, {
      'ast-grep.napi.node': 'native',
    });
    addPackage(root, '@vue/compiler-sfc', {}, {
      'dist/compiler-sfc.cjs.js': 'module.exports = 1;',
      'dist/compiler-sfc.esm-browser.js': 'browser bundle',
      'README.md': 'docs',
    });
    addPackage(root, 'sqlite-vec', {
      optionalDependencies: { 'sqlite-vec-darwin-arm64': '1' },
    }, { 'index.js': 'module.exports = 1;' });
    addPackage(root, 'sqlite-vec-darwin-arm64', { os: ['darwin'], cpu: ['arm64'] }, {
      'vec0.dylib': 'native',
    });

    const rustBin = path.join(root, 'fake-rust-engine');
    write(root, 'fake-rust-engine', "#!/bin/sh\nprintf 'RUST:%s\\n' \"$*\"\nexit 0\n");
    if (process.platform !== 'win32') fs.chmodSync(rustBin, 0o755);

    const out = fs.mkdtempSync(path.join(os.tmpdir(), 'tm-stage-out-'));
    tempDirs.push(out);
    return { root, rustBin, out };
  }

  it('stages the full trimmed TS payload when no Rust engine is available', async () => {
    const { stageServer: stage, PAYLOAD_GRAMMARS } = await stageServer();
    const { root, out } = fixture(PAYLOAD_GRAMMARS);
    const result = stage({
      repoRoot: root,
      payloadDir: out,
      targetOs: 'darwin',
      targetArch: 'arm64',
    });
    expect(result.mode).toBe('ts');
    expect(result.rust.staged).toBe(false);

    // Full TS server stays intact, minus duplicated/dev inputs.
    expect(existsSync(path.join(out, 'dist', 'cli.js'))).toBe(true);
    expect(readFileSync(path.join(out, 'dist', 'cli.js'), 'utf8')).toContain('TS_CLI:');
    expect(existsSync(path.join(out, 'dist', 'local-backend.js'))).toBe(true);
    expect(existsSync(path.join(out, 'dist', 'index.js'))).toBe(false);
    expect(existsSync(path.join(out, 'dist', 'cli.js.map'))).toBe(false);
    expect(existsSync(path.join(out, 'dist', 'cli.d.ts'))).toBe(false);
    expect(existsSync(path.join(out, 'dist', 'grammars', 'bash', 'tree-sitter-bash.wasm'))).toBe(true);
    expect(existsSync(path.join(out, 'dist', 'grammars', 'bash', 'highlights.scm'))).toBe(false);
    expect(
      existsSync(path.join(out, 'dist', 'grammars', 'bash', 'tree-sitter-bash.wasm.sigstore.json')),
    ).toBe(false);
    expect(existsSync(path.join(out, 'node_modules', 'tree-sitter-wasm'))).toBe(false);
    expect(existsSync(path.join(out, 'node_modules', 'better-sqlite3', 'deps'))).toBe(false);
    expect(existsSync(path.join(out, 'node_modules', 'better-sqlite3', 'src'))).toBe(false);
    expect(
      existsSync(path.join(out, 'node_modules', 'better-sqlite3', 'prebuilds', 'linux-x64.node')),
    ).toBe(false);
    expect(
      existsSync(path.join(out, 'node_modules', 'better-sqlite3', 'prebuilds', 'darwin-arm64.node')),
    ).toBe(true);
    expect(existsSync(path.join(out, 'node_modules', 'web-tree-sitter', 'debug'))).toBe(false);
    expect(existsSync(path.join(out, 'node_modules', 'node-addon-api', 'napi.h'))).toBe(false);
    expect(
      existsSync(
        path.join(out, 'node_modules', '@vue', 'compiler-sfc', 'dist', 'compiler-sfc.esm-browser.js'),
      ),
    ).toBe(false);
    expect(existsSync(path.join(out, 'node_modules', '@ast-grep', 'napi'))).toBe(true);
    expect(existsSync(path.join(out, 'hooks', 'trace-mcp-launcher.sh'))).toBe(true);
    expect(existsSync(path.join(out, 'bundled-in-app'))).toBe(true);
  });

  it('keeps the full TS payload by default even when a Rust engine is available', async () => {
    const { stageServer: stage, PAYLOAD_GRAMMARS } = await stageServer();
    const { root, rustBin, out } = fixture(PAYLOAD_GRAMMARS);
    const result = stage({
      repoRoot: root,
      payloadDir: out,
      targetOs: 'darwin',
      targetArch: 'arm64',
      rustBin,
    });
    expect(result.mode).toBe('ts');
    expect(result.rust.staged).toBe(true);
    expect(readFileSync(path.join(out, 'dist', 'cli.js'), 'utf8')).toContain('TS_CLI:');
    expect(existsSync(path.join(out, 'dist', 'cli-ts.js'))).toBe(false);
    expect(existsSync(path.join(out, 'dist', 'local-backend.js'))).toBe(true);
    expect(existsSync(path.join(out, 'node_modules', '@ast-grep', 'napi'))).toBe(true);
    expect(existsSync(path.join(out, 'bin', 'trace-mcp'))).toBe(true);
  });

  it('stages the slim Rust payload when opted in with one binary and only the CLI fallback closure', async () => {
    const { stageServer: stage, PAYLOAD_GRAMMARS } = await stageServer();
    const { root, rustBin, out } = fixture(PAYLOAD_GRAMMARS);
    const result = stage({
      repoRoot: root,
      payloadDir: out,
      targetOs: 'darwin',
      targetArch: 'arm64',
      rustBin,
      slimRustPayload: true,
    });
    expect(result.mode).toBe('rust');
    expect(result.rust.staged).toBe(true);

    expect(existsSync(path.join(out, 'bin', 'trace-mcp'))).toBe(true);
    const nested = path.join(out, 'node_modules', '@trace-mcp', 'cli-darwin-arm64', 'bin', 'trace-mcp');
    expect(existsSync(nested)).toBe(true);
    if (process.platform !== 'win32') {
      expect(fs.lstatSync(nested).isSymbolicLink()).toBe(true);
      expect(fs.realpathSync(nested)).toBe(fs.realpathSync(path.join(out, 'bin', 'trace-mcp')));
    }

    // The slim payload replaces the full TS server with the bridge + TS CLI
    // for config/daemon-control commands, and only stages the three eager
    // native roots.
    const bridge = readFileSync(path.join(out, 'dist', 'cli.js'), 'utf8');
    expect(bridge).toContain("import('./cli-ts.js')");
    expect(readFileSync(path.join(out, 'dist', 'cli-ts.js'), 'utf8')).toContain('TS_CLI:');
    expect(existsSync(path.join(out, 'dist', 'local-backend.js'))).toBe(false);
    expect(existsSync(path.join(out, 'dist', 'index.js'))).toBe(false);
    expect(existsSync(path.join(out, 'dist', 'grammars'))).toBe(false);
    expect(existsSync(path.join(out, 'dist', 'benchmark-lab', 'fixtures', '01.json'))).toBe(true);
    expect(existsSync(path.join(out, 'node_modules', 'better-sqlite3'))).toBe(true);
    expect(existsSync(path.join(out, 'node_modules', 'web-tree-sitter'))).toBe(true);
    expect(existsSync(path.join(out, 'node_modules', 'oxc-resolver'))).toBe(true);
    expect(existsSync(path.join(out, 'node_modules', '@ast-grep'))).toBe(false);
    expect(existsSync(path.join(out, 'node_modules', '@vue'))).toBe(false);
    expect(existsSync(path.join(out, 'node_modules', '@parcel'))).toBe(false);
    expect(existsSync(path.join(out, 'node_modules', 'sqlite-vec'))).toBe(false);
    expect(existsSync(path.join(out, 'hooks', 'trace-mcp-launcher.sh'))).toBe(true);
  });

  it('keeps the full TS payload when fullTsPayload overrides slimRustPayload', async () => {
    const { stageServer: stage, PAYLOAD_GRAMMARS } = await stageServer();
    const { root, rustBin, out } = fixture(PAYLOAD_GRAMMARS);
    const result = stage({
      repoRoot: root,
      payloadDir: out,
      targetOs: 'darwin',
      targetArch: 'arm64',
      rustBin,
      slimRustPayload: true,
      fullTsPayload: true,
    });
    expect(result.mode).toBe('ts');
    expect(result.rust.staged).toBe(true);
    expect(readFileSync(path.join(out, 'dist', 'cli.js'), 'utf8')).toContain('TS_CLI:');
    expect(existsSync(path.join(out, 'dist', 'local-backend.js'))).toBe(true);
    expect(existsSync(path.join(out, 'node_modules', '@ast-grep', 'napi'))).toBe(true);
    expect(existsSync(path.join(out, 'bin', 'trace-mcp'))).toBe(true);
  });

  it('fails closed when Rust is required but missing', async () => {
    const { stageServer: stage, PAYLOAD_GRAMMARS } = await stageServer();
    const { root, out } = fixture(PAYLOAD_GRAMMARS);
    expect(() =>
      stage({
        repoRoot: root,
        payloadDir: out,
        targetOs: 'darwin',
        targetArch: 'arm64',
        requireRust: true,
      }),
    ).toThrow(/no Rust binary for darwin-arm64/);
  });

  it.skipIf(process.platform === 'win32')(
    'bridge routes serve/preset/index commands to Rust and config commands to TS',
    async () => {
      const { stageServer: stage, PAYLOAD_GRAMMARS } = await stageServer();
      const { root, rustBin, out } = fixture(PAYLOAD_GRAMMARS);
      stage({
        repoRoot: root,
        payloadDir: out,
        targetOs: 'darwin',
        targetArch: 'arm64',
        rustBin,
        slimRustPayload: true,
      });
      const env = { ...process.env };
      delete env.TRACE_MCP_NO_RUST;
      delete env.TRACE_MCP_ENGINE;
      delete env.TRACE_ENGINE;
      const bridge = path.join(out, 'dist', 'cli.js');
      const run = (args: string[]) =>
        execFileSync(process.execPath, [bridge, ...args], { encoding: 'utf8', env }).trim();

      for (const [args, expected] of [
        [['serve', '--preset', 'core'], 'RUST:serve --preset core'],
        [['--preset', 'core'], 'RUST:serve --preset core'],
        [['--preset=core'], 'RUST:serve --preset=core'],
        [['index', '.', '--force'], 'RUST:index . --force'],
        [['index-file', '/tmp/a.ts'], 'RUST:index-file /tmp/a.ts'],
        [['add', '.', '--json'], 'RUST:add . --json'],
        [['init', '--index'], 'RUST:init --index'],
        [['--version'], 'TS_CLI:--version'],
        [['init', '--yes'], 'TS_CLI:init --yes'],
        [['clients', 'status', '--json'], 'TS_CLI:clients status --json'],
        [['setup-hooks', '--global'], 'TS_CLI:setup-hooks --global'],
        [['daemon', 'start'], 'TS_CLI:daemon start'],
        [['daemon', 'restart'], 'TS_CLI:daemon restart'],
        [['daemon', 'stop'], 'TS_CLI:daemon stop'],
      ] as const) {
        expect(run([...args])).toBe(expected);
      }
    },
  );

  it.skipIf(process.platform === 'win32')(
    'bridge marks the trimmed TS CLI as a slim payload so init skips reindexing',
    async () => {
      const { stageServer: stage, PAYLOAD_GRAMMARS } = await stageServer();
      const { root, rustBin, out } = fixture(PAYLOAD_GRAMMARS);
      stage({
        repoRoot: root,
        payloadDir: out,
        targetOs: 'darwin',
        targetArch: 'arm64',
        rustBin,
        slimRustPayload: true,
      });
      // Replace the staged fallback with one that echoes the marker env.
      write(
        out,
        'dist/cli-ts.js',
        "console.log('SLIM:' + (process.env.TRACE_MCP_SLIM_PAYLOAD ?? ''));\n",
      );
      const env = { ...process.env };
      delete env.TRACE_MCP_NO_RUST;
      delete env.TRACE_MCP_ENGINE;
      delete env.TRACE_ENGINE;
      delete env.TRACE_MCP_SLIM_PAYLOAD;
      const bridge = path.join(out, 'dist', 'cli.js');
      const output = execFileSync(process.execPath, [bridge, 'init', '--yes'], {
        encoding: 'utf8',
        env,
      }).trim();
      expect(output).toBe('SLIM:1');
    },
  );

  it.skipIf(process.platform === 'win32')(
    'bridge exits with numeric signal status when the supervised child dies by signal',
    async () => {
      const { stageServer: stage, PAYLOAD_GRAMMARS } = await stageServer();
      const { root, rustBin, out } = fixture(PAYLOAD_GRAMMARS);
      fs.writeFileSync(rustBin, '#!/bin/sh\nkill -TERM $$\nsleep 1\n');
      fs.chmodSync(rustBin, 0o755);
      stage({
        repoRoot: root,
        payloadDir: out,
        targetOs: 'darwin',
        targetArch: 'arm64',
        rustBin,
        slimRustPayload: true,
      });
      // Force the supervised-spawn fallback instead of process.execve.
      write(root, 'no-execve.cjs', 'process.execve = undefined;\n');
      const env = { ...process.env };
      delete env.TRACE_MCP_NO_RUST;
      delete env.TRACE_MCP_ENGINE;
      delete env.TRACE_ENGINE;
      const bridge = path.join(out, 'dist', 'cli.js');
      const result = spawnSync(
        process.execPath,
        ['-r', path.join(root, 'no-execve.cjs'), bridge, 'serve'],
        { encoding: 'utf8', env, timeout: 5000 },
      );
      expect(result.error).toBeUndefined();
      expect(result.signal).toBeNull();
      expect(result.status).toBe(128 + os.constants.signals.SIGTERM);
    },
  );
});
