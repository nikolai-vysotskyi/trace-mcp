#!/usr/bin/env node

/**
 * Keep `rust/Cargo.lock`'s workspace-member versions equal to
 * `rust/Cargo.toml`'s `[workspace.package].version`.
 *
 * release-please already updates both files through `extra-files`
 * (`rust/Cargo.toml` `$.workspace.package.version` and `rust/Cargo.lock`
 * `$.package[?(!@.source)].version`), so a normal release PR is already in
 * sync. The release workflow invokes this before `cargo build --locked` as a
 * fail-safe: it rewrites only the `version` lines of source-less `[[package]]`
 * entries (the workspace members), never dependencies or checksums, so
 * `--locked` still catches real lockfile drift.
 *
 * Usage:
 *   node scripts/sync-rust-workspace-version.mjs [--root <repo>] [--check]
 */

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);
const DEFAULT_ROOT = path.resolve(path.dirname(__filename), '..');
const VERSION_PATTERN = /^\d+\.\d+\.\d+(?:[-+][0-9A-Za-z.-]+)?$/;

/** Read `[workspace.package].version` from a Cargo.toml document. */
export function readWorkspaceVersion(cargoToml) {
  let inSection = false;
  for (const rawLine of cargoToml.split(/\r?\n/)) {
    const line = rawLine.trim();
    if (line.startsWith('[') && line.endsWith(']')) {
      inSection = line === '[workspace.package]';
      continue;
    }
    if (!inSection) continue;
    const match = line.match(/^version\s*=\s*"([^"]+)"$/);
    if (!match) continue;
    if (!VERSION_PATTERN.test(match[1])) {
      throw new Error(`Invalid [workspace.package] version: ${JSON.stringify(match[1])}`);
    }
    return match[1];
  }
  throw new Error('rust/Cargo.toml is missing [workspace.package].version');
}

/**
 * Rewrite source-less `[[package]]` version lines in Cargo.lock text.
 * Returns the updated content plus the number of changed lines and matched
 * workspace packages; dependency entries (with a `source`) are untouched.
 */
export function syncLockContent(lockText, version) {
  if (!VERSION_PATTERN.test(version)) {
    throw new Error(`Invalid workspace version: ${JSON.stringify(version)}`);
  }
  const newline = lockText.includes('\r\n') ? '\r\n' : '\n';
  const lines = lockText.split(/\r?\n/);
  let inPackage = false;
  let hasSource = false;
  let versionIndex = -1;
  let memberCount = 0;
  let changed = 0;

  const finalize = () => {
    if (!inPackage || hasSource) return;
    memberCount += 1;
    if (versionIndex === -1) {
      throw new Error('Workspace [[package]] entry is missing a version line');
    }
    const replacement = `version = "${version}"`;
    if (lines[versionIndex] !== replacement) {
      lines[versionIndex] = replacement;
      changed += 1;
    }
  };

  for (let i = 0; i < lines.length; i += 1) {
    const line = lines[i];
    const trimmed = line.trim();
    if (trimmed === '[[package]]') {
      finalize();
      inPackage = true;
      hasSource = false;
      versionIndex = -1;
      continue;
    }
    if (inPackage && trimmed.startsWith('[') && trimmed.endsWith(']')) {
      finalize();
      inPackage = false;
      continue;
    }
    if (!inPackage) continue;
    if (/^source\s*=/.test(trimmed)) {
      hasSource = true;
    } else if (/^version\s*=/.test(trimmed)) {
      versionIndex = i;
    }
  }
  finalize();

  if (memberCount === 0) {
    throw new Error('rust/Cargo.lock has no source-less [[package]] workspace entries');
  }
  return { content: lines.join(newline), changed, memberCount };
}

export function syncRustWorkspaceVersion({ root = DEFAULT_ROOT, check = false } = {}) {
  const cargoPath = path.join(root, 'rust', 'Cargo.toml');
  const lockPath = path.join(root, 'rust', 'Cargo.lock');
  const version = readWorkspaceVersion(fs.readFileSync(cargoPath, 'utf8'));
  const result = syncLockContent(fs.readFileSync(lockPath, 'utf8'), version);
  if (!check && result.changed > 0) {
    fs.writeFileSync(lockPath, result.content);
  }
  return { version, ...result };
}

function main() {
  let root = DEFAULT_ROOT;
  let check = false;
  const args = process.argv.slice(2);
  for (let i = 0; i < args.length; i += 1) {
    const arg = args[i];
    if (arg === '--check') {
      check = true;
    } else if (arg === '--root' && args[i + 1]) {
      root = path.resolve(process.cwd(), args[++i]);
    } else if (arg === '--help' || arg === '-h') {
      console.log('usage: node scripts/sync-rust-workspace-version.mjs [--root <repo>] [--check]');
      return;
    } else {
      throw new Error(`Unknown argument: ${arg}`);
    }
  }

  const result = syncRustWorkspaceVersion({ root, check });
  if (check && result.changed > 0) {
    console.error(
      `rust/Cargo.lock workspace versions differ from rust/Cargo.toml ${result.version} ` +
        `(${result.changed} line(s)); run node scripts/sync-rust-workspace-version.mjs`,
    );
    process.exit(1);
  }
  if (result.changed > 0) {
    console.log(
      `Synced ${result.changed} workspace package version line(s) in rust/Cargo.lock ` +
        `to ${result.version} (${result.memberCount} packages).`,
    );
  } else {
    console.log(
      `rust/Cargo.lock workspace versions already match rust/Cargo.toml ${result.version} ` +
        `(${result.memberCount} packages).`,
    );
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === __filename) {
  main();
}
