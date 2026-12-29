/**
 * `trace-mcp demo` — offline reject/restore/accept demonstration.
 *
 * Runs the same patch verification primitives as `verify_patch` (isolated copy,
 * path allowlist, in-memory patch plan, real check execution) on a throwaway
 * project under os.tmpdir(). No project index, login, network, or model call is
 * involved, and the temporary directory is removed before returning.
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { Command } from 'commander';
import { resolveChecks, runChecks } from '../tools/verification/checks.js';
import { createIsolatedCopy } from '../tools/verification/isolated-copy.js';
import {
  allowedPathsFor,
  planPatch,
  resolveContainedPath,
  touchedPaths,
  validateWriteTarget,
} from '../tools/verification/patch-plan.js';
import type { TaskPack } from '../tools/verification/types.js';

const DEMO_FILE = 'settings.txt';
const DEMO_INITIAL = 'VALUE=350\nLIMIT=3\n';
const DEMO_REJECTED = 374;
const DEMO_ACCEPTED = 375;
const DEMO_FINAL = 'VALUE=375\nLIMIT=3\n';
const CHECK_NAME = 'value contract';
const CHECK_TIMEOUT_MS = 15_000;

// The check is an argv array (not a shell string), so it behaves the same on
// every OS. It reads the file from the isolated copy's cwd.
const CHECK_SOURCE =
  "import fs from 'node:fs';" +
  "const text = fs.readFileSync('settings.txt', 'utf8');" +
  'const value = /^VALUE=(\\d+)$/m.exec(text)?.[1];' +
  'const limit = /^LIMIT=(\\d+)$/m.exec(text)?.[1];' +
  "if (value !== '375' || limit !== '3') {" +
  "  console.error(`value contract: expected VALUE=375 and LIMIT=3, got VALUE=${value ?? 'missing'} LIMIT=${limit ?? 'missing'}`);" +
  '  process.exit(1);' +
  '}';

export interface DemoResult {
  ok: boolean;
  rejected: number | null;
  reason: string | null;
  restored: boolean;
  accepted: number | null;
  final: string | null;
  model_calls: 0;
  error?: string;
}

export interface DemoOptions {
  /** Override the parent directory for the temporary workspace (tests). */
  tmpRoot?: string;
}

interface AttemptResult {
  ok: boolean;
  reason?: string;
}

function failure(error: string, partial: Partial<DemoResult> = {}): DemoResult {
  return {
    ok: false,
    rejected: partial.rejected ?? null,
    reason: partial.reason ?? null,
    restored: partial.restored ?? false,
    accepted: partial.accepted ?? null,
    final: partial.final ?? null,
    model_calls: 0,
    error,
  };
}

function readIfExists(absPath: string): string | null {
  try {
    return fs.readFileSync(absPath, 'utf8');
  } catch {
    return null;
  }
}

/**
 * Verify a patch in an isolated copy and, when it passes and `applyToReal` is
 * set, re-plan against the real workspace and write there. Mirrors the
 * verify_patch flow without its on-disk task pack/log store.
 */
async function attemptPatch(
  root: string,
  pack: TaskPack,
  allowed: Set<string>,
  patch: unknown,
  applyToReal: boolean,
): Promise<AttemptResult> {
  const copy = createIsolatedCopy(root);
  try {
    const touched = touchedPaths(patch);
    const preImages = new Map<string, string | null>();
    for (const rel of touched) {
      const contained = resolveContainedPath(copy.dir, rel);
      if (!contained.ok) return { ok: false, reason: contained.error };
      preImages.set(rel, readIfExists(contained.abs));
    }

    const planned = planPatch(preImages, patch, { root: copy.dir, allowed });
    if (!planned.ok) return { ok: false, reason: planned.error };

    for (const [rel, content] of planned.plan.writes) {
      const target = validateWriteTarget(copy.dir, rel);
      if (!target.ok) return { ok: false, reason: target.error };
      fs.mkdirSync(path.dirname(target.abs), { recursive: true });
      fs.writeFileSync(target.abs, content, 'utf8');
    }

    const checks = resolveChecks(
      pack,
      { run_detected: false, timeout_ms: CHECK_TIMEOUT_MS },
      planned.plan.changedFiles,
      copy.dir,
    );
    if (checks.length === 0) return { ok: false, reason: 'no checks configured' };
    const executed = await runChecks(checks, copy.dir);
    const failed = executed.find((result) => !result.ok);
    if (failed) return { ok: false, reason: failed.failure ?? `${failed.name} failed` };

    if (applyToReal) {
      const realPreImages = new Map<string, string | null>();
      for (const rel of touched) {
        const contained = resolveContainedPath(root, rel);
        if (!contained.ok) return { ok: false, reason: contained.error };
        const current = readIfExists(contained.abs);
        if (current !== (preImages.get(rel) ?? null)) {
          return { ok: false, reason: 'workspace changed during verification' };
        }
        realPreImages.set(rel, current);
      }
      const realPlanned = planPatch(realPreImages, patch, { root, allowed });
      if (!realPlanned.ok) return { ok: false, reason: realPlanned.error };
      for (const [rel, content] of realPlanned.plan.writes) {
        const target = validateWriteTarget(root, rel);
        if (!target.ok) return { ok: false, reason: target.error };
        fs.mkdirSync(path.dirname(target.abs), { recursive: true });
        fs.writeFileSync(target.abs, content, 'utf8');
      }
    }

    return { ok: true };
  } finally {
    copy.cleanup();
  }
}

/** Run the offline demonstration and return its JSON-shaped result. */
export async function runDemo(opts: DemoOptions = {}): Promise<DemoResult> {
  const tmpRoot = opts.tmpRoot ?? os.tmpdir();
  let base: string | undefined;
  try {
    base = fs.mkdtempSync(path.join(tmpRoot, 'trace-demo-'));
    const root = path.join(base, 'work');
    fs.mkdirSync(root, { recursive: true });
    const filePath = path.join(root, DEMO_FILE);
    fs.writeFileSync(filePath, DEMO_INITIAL, 'utf8');

    const pack: TaskPack = {
      packId: 'demo',
      task: 'offline reject/restore/accept demo',
      mode: 'edit',
      root,
      files: [{ path: DEMO_FILE, status: 'existing' }],
      checks: [
        {
          name: CHECK_NAME,
          command: [process.execPath, '--input-type=module', '-e', CHECK_SOURCE],
          timeoutMs: CHECK_TIMEOUT_MS,
        },
      ],
    };
    const allowed = allowedPathsFor(pack);

    const badPatch = {
      edits: [{ file: DEMO_FILE, old: 'VALUE=350', new: `VALUE=${DEMO_REJECTED}` }],
    };
    const bad = await attemptPatch(root, pack, allowed, badPatch, false);
    if (bad.ok)
      return failure('invalid patch was unexpectedly accepted', { rejected: DEMO_REJECTED });

    const restored = fs.readFileSync(filePath, 'utf8') === DEMO_INITIAL;
    if (!restored) {
      return failure('file was not restored after rejection', {
        rejected: DEMO_REJECTED,
        reason: bad.reason ?? null,
      });
    }

    const goodPatch = {
      edits: [{ file: DEMO_FILE, old: 'VALUE=350', new: `VALUE=${DEMO_ACCEPTED}` }],
    };
    const good = await attemptPatch(root, pack, allowed, goodPatch, true);
    if (!good.ok) {
      return failure(`valid patch failed: ${good.reason ?? 'verification failed'}`, {
        rejected: DEMO_REJECTED,
        reason: bad.reason ?? null,
        restored: true,
      });
    }

    const final = fs.readFileSync(filePath, 'utf8');
    if (final !== DEMO_FINAL) {
      return failure('valid patch did not produce the expected file', {
        rejected: DEMO_REJECTED,
        reason: bad.reason ?? null,
        restored: true,
        accepted: DEMO_ACCEPTED,
        final,
      });
    }

    return {
      ok: true,
      rejected: DEMO_REJECTED,
      reason: bad.reason ?? 'check failed',
      restored: true,
      accepted: DEMO_ACCEPTED,
      final,
      model_calls: 0,
    };
  } catch (err) {
    return failure(err instanceof Error ? err.message : String(err));
  } finally {
    if (base) {
      try {
        fs.rmSync(base, { recursive: true, force: true });
      } catch {
        /* best-effort temp cleanup */
      }
    }
  }
}

/** Print the demo result and set a non-zero exit code when the self-check failed. */
export async function runDemoCommand(opts: DemoOptions = {}): Promise<void> {
  const result = await runDemo(opts);
  process.stdout.write(`${JSON.stringify(result)}\n`);
  process.exitCode = result.ok ? 0 : 1;
}

export const demoCommand = new Command('demo')
  .description('Offline demo: reject an invalid patch, restore the file, then apply a valid one')
  .allowUnknownOption()
  .allowExcessArguments()
  .action(async (_options: Record<string, unknown>, command: Command) => {
    if (command.args.length > 0) {
      process.stderr.write(`error: demo takes no arguments (got: ${command.args.join(' ')})\n`);
      process.exitCode = 2;
      return;
    }
    await runDemoCommand();
  });
