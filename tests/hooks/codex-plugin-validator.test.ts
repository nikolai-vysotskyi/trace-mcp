/**
 * Runs the Codex plugin's offline validator as a test: it asserts hook/manifest
 * wiring (catch-all PreToolUse/PostToolUse, rules backstop) and executes the
 * guard + post-tool hooks against synthetic Codex payloads (apply_patch deny,
 * pack-budget rewrite, post-pack stop, post-apply latch, fallback when the
 * server is unavailable). Runs in an isolated temp dir; never touches ~/.codex.
 */
import { execFileSync, spawnSync } from 'node:child_process';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const VALIDATOR = path.resolve(__dirname, '../../.codex-plugin/hooks/validate-codex-hooks.sh');

describe('Codex plugin hooks — offline validator', () => {
  it('passes all contract checks', () => {
    const out = execFileSync('bash', [VALIDATOR], {
      encoding: 'utf8',
      timeout: 60_000,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    expect(out).toContain('0 failed');
    // The hooks parse JSON with jq; Git Bash on Windows runners does not ship
    // it, and the validator skips the hook-execution contracts with a notice.
    const hasJq = spawnSync('bash', ['-c', 'command -v jq'], { stdio: 'ignore' }).status === 0;
    if (!hasJq) {
      expect(out).toContain('skip - hook execution contracts');
      return;
    }
    expect(out).toContain('apply_patch on a source file is denied');
    expect(out).toContain('post-pack stop denies Bash');
  });
});
