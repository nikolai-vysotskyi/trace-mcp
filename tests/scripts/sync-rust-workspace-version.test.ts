import { execFileSync } from 'node:child_process';
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { describe, expect, it } from 'vitest';

const scriptPath = path.join(
  path.dirname(fileURLToPath(import.meta.url)),
  '..',
  '..',
  'scripts',
  'sync-rust-workspace-version.mjs',
);

const { readWorkspaceVersion, syncLockContent, syncRustWorkspaceVersion } = (await import(
  scriptPath
)) as {
  readWorkspaceVersion: (cargoToml: string) => string;
  syncLockContent: (
    lockText: string,
    version: string,
  ) => { content: string; changed: number; memberCount: number };
  syncRustWorkspaceVersion: (options?: { root?: string; check?: boolean }) => {
    version: string;
    content: string;
    changed: number;
    memberCount: number;
  };
};

const CARGO_TOML = `[workspace]
members = ["crates/a", "crates/b"]

[workspace.package]
version = "3.48.1"
edition = "2021"
`;

const LOCK = `# generated
version = 4

[[package]]
name = "serde"
version = "1.0.228"
source = "registry+https://github.com/rust-lang/crates.io-index"
checksum = "abc"

[[package]]
name = "trace-core"
version = "3.48.1"
dependencies = [
 "serde",
]

[[package]]
name = "trace-cli"
version = "3.48.1"
`;

describe('sync-rust-workspace-version', () => {
  it('reads [workspace.package].version only from that table', () => {
    expect(readWorkspaceVersion(CARGO_TOML)).toBe('3.48.1');
    expect(readWorkspaceVersion('[workspace.package]\nversion = "4.0.0"\nedition = "2021"\n')).toBe(
      '4.0.0',
    );
    expect(() => readWorkspaceVersion('[package]\nversion = "9.9.9"\n')).toThrow(
      '[workspace.package].version',
    );
  });

  it('rewrites only source-less workspace package versions', () => {
    const result = syncLockContent(LOCK, '4.0.0');
    expect(result.memberCount).toBe(2);
    expect(result.changed).toBe(2);
    expect(result.content).toContain('name = "serde"\nversion = "1.0.228"');
    expect(result.content).toContain('name = "trace-core"\nversion = "4.0.0"');
    expect(result.content).toContain('name = "trace-cli"\nversion = "4.0.0"');
    expect(result.content).not.toContain('version = "3.48.1"');
    const again = syncLockContent(result.content, '4.0.0');
    expect(again.changed).toBe(0);
  });

  it('writes in normal mode and reports drift without writing in --check mode', () => {
    const root = fs.mkdtempSync(path.join(os.tmpdir(), 'rust-version-sync-'));
    try {
      const driftedCargo = CARGO_TOML.replace('version = "3.48.1"', 'version = "4.0.0"');
      fs.mkdirSync(path.join(root, 'rust'), { recursive: true });
      fs.writeFileSync(path.join(root, 'rust', 'Cargo.toml'), driftedCargo);
      fs.writeFileSync(path.join(root, 'rust', 'Cargo.lock'), LOCK);

      const checked = syncRustWorkspaceVersion({ root, check: true });
      expect(checked.changed).toBe(2);
      expect(fs.readFileSync(path.join(root, 'rust', 'Cargo.lock'), 'utf8')).toBe(LOCK);

      const synced = syncRustWorkspaceVersion({ root });
      expect(synced.changed).toBe(2);
      expect(synced.content).toContain('name = "trace-core"\nversion = "4.0.0"');
      expect(fs.readFileSync(path.join(root, 'rust', 'Cargo.lock'), 'utf8')).toBe(synced.content);
      expect(syncRustWorkspaceVersion({ root, check: true }).changed).toBe(0);
    } finally {
      fs.rmSync(root, { recursive: true, force: true });
    }
  });

  it('passes --check on the committed workspace', () => {
    const out = execFileSync(process.execPath, [scriptPath, '--check'], { encoding: 'utf8' });
    expect(out).toContain('already match rust/Cargo.toml');
  });
});
