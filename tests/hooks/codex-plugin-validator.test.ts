/**
 * Runs the Codex plugin's offline validator as a test: it asserts hook/manifest
 * wiring (catch-all PreToolUse/PostToolUse, rules backstop) and executes the
 * guard + post-tool hooks against synthetic Codex payloads (apply_patch deny,
 * pack-budget rewrite, post-pack stop, post-apply latch, fallback when the
 * server is unavailable). Runs in an isolated temp dir; never touches ~/.codex.
 */
import { execFileSync } from 'node:child_process';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

const VALIDATOR = path.resolve(__dirname, '../../.codex-plugin/hooks/validate-codex-hooks.sh');

describe('Codex plugin hooks — offline validator', () => {
  it('passes all contract checks', { timeout: 95_000 }, () => {
    const out = execFileSync('bash', [VALIDATOR], {
      encoding: 'utf8',
      timeout: 90_000,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    expect(out).toContain('0 failed');
    // The validator permits a local run without jq and requires it in CI.
    if (process.env.CI !== 'true' && out.includes('skip - hook execution contracts')) {
      return;
    }
    expect(out).toContain('SessionStart emits valid additionalContext JSON');
    expect(out).toContain('apply_patch on a source file is denied');
    expect(out).toContain('post-pack stop denies Bash');
    expect(out).toContain('post-pack recovery allows the first search-class call after a pack');
    expect(out).toContain('post-pack recovery allows one get_task_context re-pack');
    expect(out).toContain('failed verify_patch re-opens recovery');
    expect(out).toContain('post-pack recovery never relaxes native apply_patch');
  });
});
