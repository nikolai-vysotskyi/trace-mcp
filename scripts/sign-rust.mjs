#!/usr/bin/env node

/**
 * sign-rust.mjs — sign a standalone macOS Rust binary with Developer ID +
 * hardened runtime + secure timestamp, then verify the signature and assert a
 * TeamIdentifier is present (packaging spec §6.1).
 *
 * Raw Mach-O binaries cannot be stapled; notarization of the app/DMG remains
 * electron-builder's job. Signing is mandatory before distribution because a
 * hardened-runtime binary without a secure timestamp fails Gatekeeper.
 *
 * Usage:
 *   CODESIGN_IDENTITY="Developer ID Application: Example (TEAMID)" \
 *     node scripts/sign-rust.mjs --file target/release/trace-mcp [--keychain path] [--json]
 *
 * Never pass a local .pfx/certificate through the repo; identities come from
 * the protected release environment (`CSC_LINK` imported into a temporary
 * keychain by CI, or `CODESIGN_IDENTITY` + existing keychain).
 */

import { spawnSync } from 'node:child_process';
import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const __filename = fileURLToPath(import.meta.url);

/** Build the `codesign` argument list for signing a standalone binary. */
export function buildCodesignArgs(file, { identity, keychain } = {}) {
  if (!identity) {
    throw new Error(
      'Missing signing identity: pass --identity or set CODESIGN_IDENTITY / APPLE_SIGNING_IDENTITY',
    );
  }
  const args = ['--force', '--options', 'runtime', '--timestamp', '--sign', identity];
  if (keychain) args.push('--keychain', keychain);
  args.push(file);
  return args;
}

/** Extract the TeamIdentifier from `codesign -dv --verbose=4` output. */
export function parseTeamIdentifier(output) {
  const match = output.match(/^TeamIdentifier=(.+)$/m);
  if (!match) return null;
  const value = match[1].trim();
  if (!value || value === 'not set') return null;
  return value;
}

/**
 * Sign one binary and verify the result. Throws on any failure.
 * @param {{ file: string, identity?: string, keychain?: string, run?: Function }} opts
 */
export function signBinary({ file, identity, keychain, run }) {
  if (!fs.existsSync(file) || !fs.statSync(file).isFile()) {
    throw new Error(`Binary not found or not a regular file: ${file}`);
  }
  const exec =
    run ??
    ((command, args) =>
      spawnSync(command, args, { encoding: 'utf-8' }));
  const resolvedIdentity =
    identity ||
    process.env.CODESIGN_IDENTITY ||
    process.env.APPLE_SIGNING_IDENTITY ||
    '';
  const signArgs = buildCodesignArgs(file, { identity: resolvedIdentity, keychain });
  const sign = exec('codesign', signArgs);
  if (sign.error || sign.status !== 0) {
    throw new Error(
      `codesign sign failed for ${file}: ${sign.error?.message ?? (sign.stderr || sign.stdout || '').trim()}`,
    );
  }
  const verify = exec('codesign', ['--verify', '--strict', '--verbose=2', file]);
  if (verify.error || verify.status !== 0) {
    throw new Error(
      `codesign verify failed for ${file}: ${verify.error?.message ?? (verify.stderr || verify.stdout || '').trim()}`,
    );
  }
  const details = exec('codesign', ['-dv', '--verbose=4', file]);
  const detailsOutput = `${details.stdout ?? ''}\n${details.stderr ?? ''}`;
  if (details.error || details.status !== 0) {
    throw new Error(
      `codesign -dv failed for ${file}: ${details.error?.message ?? detailsOutput.trim()}`,
    );
  }
  const teamId = parseTeamIdentifier(detailsOutput);
  if (!teamId) {
    throw new Error(
      `codesign signature for ${file} has no TeamIdentifier (TeamIdentifier=not set) — refusing unsigned/ad-hoc output`,
    );
  }
  return { file, identity: resolvedIdentity, teamId };
}

/** Verify-only mode for an already-signed binary. */
export function verifySignature({ file, run }) {
  const exec =
    run ??
    ((command, args) => spawnSync(command, args, { encoding: 'utf-8' }));
  const verify = exec('codesign', ['--verify', '--strict', '--verbose=2', file]);
  if (verify.error || verify.status !== 0) {
    throw new Error(
      `codesign verify failed for ${file}: ${verify.error?.message ?? (verify.stderr || verify.stdout || '').trim()}`,
    );
  }
  const details = exec('codesign', ['-dv', '--verbose=4', file]);
  const detailsOutput = `${details.stdout ?? ''}\n${details.stderr ?? ''}`;
  if (details.error || details.status !== 0) {
    throw new Error(`codesign -dv failed for ${file}: ${detailsOutput.trim()}`);
  }
  const teamId = parseTeamIdentifier(detailsOutput);
  if (!teamId) {
    throw new Error(`codesign signature for ${file} has no TeamIdentifier`);
  }
  return { file, teamId };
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
      case '--file':
        opts.file = path.resolve(take());
        break;
      case '--identity':
        opts.identity = take();
        break;
      case '--keychain':
        opts.keychain = path.resolve(take());
        break;
      case '--verify-only':
        opts.verifyOnly = true;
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
    console.error(`sign-rust: ${err.message}`);
    process.exit(1);
  }
  if (opts.help) {
    console.log(
      'usage: node scripts/sign-rust.mjs --file <binary> [--identity <id>] [--keychain <path>] [--verify-only] [--json]',
    );
    return;
  }
  if (!opts.file) {
    console.error('sign-rust: --file is required');
    process.exit(1);
  }
  if (process.platform !== 'darwin') {
    console.error('sign-rust: macOS codesign is only available on macOS');
    process.exit(1);
  }
  try {
    const result = opts.verifyOnly
      ? verifySignature({ file: opts.file })
      : signBinary({
          file: opts.file,
          identity: opts.identity,
          keychain: opts.keychain,
        });
    if (opts.json) {
      console.log(JSON.stringify({ ok: true, ...result }, null, 2));
    } else {
      console.log(`Signed ${result.file} (TeamIdentifier=${result.teamId})`);
    }
  } catch (err) {
    console.error(`sign-rust: ${err.message}`);
    process.exit(1);
  }
}

if (process.argv[1] && path.resolve(process.argv[1]) === __filename) {
  main();
}
