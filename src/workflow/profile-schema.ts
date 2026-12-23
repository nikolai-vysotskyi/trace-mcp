/**
 * Project work profile — strict JSON schema + pure validation.
 *
 * A work profile is a tracked JSON document that names the files a focused
 * task may edit (or create), the checks that define done, and the purpose
 * line shown to the writer. This module owns:
 *
 *  - the hard bounds (version 1, names, counts, argv, timeouts, size);
 *  - strict JSON parsing (duplicate keys rejected, unknown keys rejected);
 *  - filesystem-independent semantic validation (path safety, case-insensitive
 *    uniqueness, check/argv safety, tool-slot consistency, self-references
 *    inside the profile text, frozen check files).
 *
 * `profile-validator.ts` layers git-worktree validation (tracked regular
 * files, symlink/traversal confinement, create-path rules, self-edit) on top.
 */
import path from 'node:path';
import { z } from 'zod';
import {
  WorkProfileValidationError,
  type WorkProfileIssue,
  type WorkProfileIssueCode,
} from './errors.js';
import { checkProfilePath, PROFILE_PATH_MAX_LENGTH } from './path-safety.js';
import { parseStrictJson, StrictJsonError } from './strict-json.js';

export const WORK_PROFILE_VERSION = 1 as const;
export const WORK_PROFILE_MAX_BYTES = 65_536;

export const WORK_PROFILE_LIMITS = {
  maxNameLength: 64,
  maxPurposeLength: 280,
  minFiles: 1,
  maxFiles: 64,
  maxCreate: 64,
  minChecks: 1,
  maxChecks: 16,
  maxArgvEntries: 64,
  maxArgvLength: 1000,
  maxPathLength: PROFILE_PATH_MAX_LENGTH,
  minTimeoutMs: 1000,
  maxTimeoutMs: 1_800_000,
} as const;

export const WORK_PROFILE_TOOL_SLOTS = [
  'build',
  'format',
  'analysis',
  'lint',
  'lsp',
  'test',
] as const;
export type WorkProfileToolSlot = (typeof WORK_PROFILE_TOOL_SLOTS)[number];

const NAME_RE = /^[a-z][a-z0-9-]{0,63}$/;
const CHECK_NAME_RE = /^[a-z0-9][a-z0-9-]{0,63}$/;
const TOOL_ID_RE = /^[a-z0-9][a-z0-9._-]{0,63}$/;
const EXECUTABLE_RE = /^[A-Za-z0-9][A-Za-z0-9._-]{0,63}$/;
const CONTROL_RE = /[\u0000-\u001f\u007f-\u009f\u2028\u2029]/;

const ToolSlotSchema = z.enum(WORK_PROFILE_TOOL_SLOTS);
const ToolIdSchema = z
  .string()
  .min(1)
  .max(64)
  .regex(TOOL_ID_RE, 'must match ^[a-z0-9][a-z0-9._-]{0,63}$');

const ProfileCheckSchema = z.strictObject({
  name: z.string().regex(CHECK_NAME_RE, 'check name must match ^[a-z0-9][a-z0-9-]{0,63}$'),
  slot: ToolSlotSchema.optional(),
  argv: z
    .array(z.string().min(1).max(WORK_PROFILE_LIMITS.maxArgvLength))
    .min(1)
    .max(WORK_PROFILE_LIMITS.maxArgvEntries),
  timeoutMs: z
    .number()
    .int()
    .min(WORK_PROFILE_LIMITS.minTimeoutMs)
    .max(WORK_PROFILE_LIMITS.maxTimeoutMs),
});

const ProfileToolsSchema = z.strictObject({
  build: ToolIdSchema.optional(),
  format: ToolIdSchema.optional(),
  analysis: ToolIdSchema.optional(),
  lint: ToolIdSchema.optional(),
  lsp: ToolIdSchema.optional(),
  test: ToolIdSchema.optional(),
});

export const WorkProfileSchema = z.strictObject({
  version: z.literal(WORK_PROFILE_VERSION),
  name: z.string().regex(NAME_RE, 'name must match ^[a-z][a-z0-9-]{0,63}$'),
  purpose: z.string().min(1).max(WORK_PROFILE_LIMITS.maxPurposeLength),
  files: z
    .array(z.string().min(1).max(WORK_PROFILE_LIMITS.maxPathLength))
    .min(WORK_PROFILE_LIMITS.minFiles)
    .max(WORK_PROFILE_LIMITS.maxFiles),
  create: z
    .array(z.string().min(1).max(WORK_PROFILE_LIMITS.maxPathLength))
    .max(WORK_PROFILE_LIMITS.maxCreate),
  checks: z
    .array(ProfileCheckSchema)
    .min(WORK_PROFILE_LIMITS.minChecks)
    .max(WORK_PROFILE_LIMITS.maxChecks),
  tools: ProfileToolsSchema.optional(),
});

export type WorkProfile = z.infer<typeof WorkProfileSchema>;
export type WorkProfileCheck = WorkProfile['checks'][number];
export type WorkProfileTools = NonNullable<WorkProfile['tools']>;

export type ParseWorkProfileResult =
  | { ok: true; profile: WorkProfile }
  | { ok: false; issues: WorkProfileIssue[] };

function normalizeCheckToken(token: string): string {
  // Treat the token as a repo-relative POSIX path: backslashes become
  // slashes, duplicate/`.` segments collapse, and a leading `./` is dropped.
  // Returns '' for tokens that do not name a path inside the repository.
  const normalized = path.posix.normalize(token.trim().replace(/\\/g, '/')).replace(/^\.\//, '');
  if (normalized === '' || normalized === '.' || normalized === '..') return '';
  if (normalized.startsWith('../')) return '';
  return normalized.toLowerCase();
}

export interface FrozenPathRef {
  /** Profile-relative path referenced by a check command. */
  path: string;
  /** Name of the check whose argv names it. */
  check: string;
}

/**
 * Paths named literally in a check command (e.g. `node check.mjs`). A work
 * profile may not list them as editable: a writer that can rewrite the check
 * can make itself pass.
 */
export function collectFrozenPaths(profile: Pick<WorkProfile, 'checks'>): FrozenPathRef[] {
  const tokens = new Map<string, string>(); // normalized token -> original check name
  for (const check of profile.checks) {
    check.argv.forEach((argv, index) => {
      // argv[0] is the executable; it only names a repo path when it contains
      // a path separator (e.g. `./scripts/check.sh` or `scripts\check.cmd`).
      if (index === 0 && !/[/\\]/.test(argv)) return;
      const normalized = normalizeCheckToken(argv);
      if (normalized.length === 0 || normalized.startsWith('-')) return;
      if (!tokens.has(normalized)) tokens.set(normalized, check.name);
    });
  }
  const refs: FrozenPathRef[] = [];
  const seen = new Set<string>();
  for (const [token, check] of tokens) {
    if (seen.has(token)) continue;
    seen.add(token);
    refs.push({ path: token, check });
  }
  return refs;
}

function isFrozenPath(
  candidate: string,
  frozen: readonly FrozenPathRef[],
): FrozenPathRef | undefined {
  const lower = candidate.toLowerCase();
  // Exact repo-relative path comparison: a check naming `scripts/check.mjs`
  // must not freeze an unrelated root `check.mjs`.
  return frozen.find((ref) => ref.path === lower);
}

/**
 * Filesystem-independent semantic validation of a schema-valid profile.
 * Returns issues in deterministic field order; an empty array means the
 * profile passes every pure rule.
 */
export function validateProfileSemantics(profile: WorkProfile): WorkProfileIssue[] {
  const issues: WorkProfileIssue[] = [];
  const push = (code: WorkProfileIssueCode, path: string, message: string): void => {
    issues.push({ code, path, message });
  };

  // ── purpose: one non-empty line ─────────────────────────────────
  if (profile.purpose.trim().length === 0) {
    push('PURPOSE', 'purpose', 'purpose must not be blank');
  } else if (CONTROL_RE.test(profile.purpose)) {
    push('PURPOSE', 'purpose', 'purpose must be a single line without control characters');
  }

  // ── checks: argv safety + duplicate names ───────────────────────
  const checkNames = new Map<string, number>();
  profile.checks.forEach((check, ci) => {
    const lowerName = check.name.toLowerCase();
    const first = checkNames.get(lowerName);
    if (first !== undefined) {
      push(
        'DUPLICATE_CHECK',
        `checks.${ci}.name`,
        `duplicate check name "${check.name}" (already used at checks.${first})`,
      );
    } else {
      checkNames.set(lowerName, ci);
    }

    if (!EXECUTABLE_RE.test(check.argv[0] as string)) {
      push(
        'ARGV',
        `checks.${ci}.argv.0`,
        `argv[0] must be a bare executable name (no path separators): "${check.argv[0]}"`,
      );
    }
    check.argv.forEach((arg, ai) => {
      if (CONTROL_RE.test(arg)) {
        push('ARGV', `checks.${ci}.argv.${ai}`, 'argv entries must not contain control characters');
      }
    });
  });

  // ── tools: every non-LSP slot needs a matching check ────────────
  if (profile.tools) {
    for (const slot of WORK_PROFILE_TOOL_SLOTS) {
      const toolId = profile.tools[slot];
      if (toolId === undefined) continue;
      if (slot === 'lsp') continue;
      const hasCheck = profile.checks.some((check) => check.slot === slot);
      if (!hasCheck) {
        push('TOOL_SLOT', `tools.${slot}`, `tools.${slot} requires a check with slot "${slot}"`);
      }
    }
  }

  // ── paths: syntax + case-insensitive uniqueness ─────────────────
  const frozen = collectFrozenPaths(profile);
  const fileKeys = new Map<string, { index: number; path: string }>();
  profile.files.forEach((filePath, fi) => {
    const syntax = checkProfilePath(filePath);
    if (!syntax.ok) {
      push(syntax.code, `files.${fi}`, syntax.message);
    }
    const lower = filePath.toLowerCase();
    const existing = fileKeys.get(lower);
    if (existing) {
      push(
        'CASE_DUPLICATE',
        `files.${fi}`,
        `duplicate path (case-insensitive): "${filePath}" collides with "${existing.path}" at files.${existing.index}`,
      );
    } else {
      fileKeys.set(lower, { index: fi, path: filePath });
    }
    const ref = isFrozenPath(filePath, frozen);
    if (ref) {
      push(
        'CHECK_FROZEN',
        `files.${fi}`,
        `path "${filePath}" is referenced by check "${ref.check}" and cannot be edited`,
      );
    }
  });

  const createKeys = new Map<string, { index: number; path: string }>();
  profile.create.forEach((createPath, ci) => {
    const syntax = checkProfilePath(createPath);
    if (!syntax.ok) {
      push(syntax.code, `create.${ci}`, syntax.message);
    }
    const lower = createPath.toLowerCase();
    const existingCreate = createKeys.get(lower);
    if (existingCreate) {
      push(
        'CASE_DUPLICATE',
        `create.${ci}`,
        `duplicate path (case-insensitive): "${createPath}" collides with "${existingCreate.path}" at create.${existingCreate.index}`,
      );
    } else {
      createKeys.set(lower, { index: ci, path: createPath });
    }
    const existingFile = fileKeys.get(lower);
    if (existingFile) {
      push(
        'CASE_DUPLICATE',
        `create.${ci}`,
        `create path "${createPath}" collides with allowed file "${existingFile.path}" at files.${existingFile.index}`,
      );
    }
    const ref = isFrozenPath(createPath, frozen);
    if (ref) {
      push(
        'CHECK_FROZEN',
        `create.${ci}`,
        `path "${createPath}" is referenced by check "${ref.check}" and cannot be created`,
      );
    }
  });

  return issues;
}

function zodIssuePath(rawPath: readonly PropertyKey[]): string {
  if (rawPath.length === 0) return '$';
  return rawPath.map((part) => String(part)).join('.');
}

/**
 * Strict parse + schema validation, returning issues instead of throwing.
 * Size is checked first so an oversized payload is never parsed.
 */
export function parseWorkProfileDetailed(text: string): ParseWorkProfileResult {
  const bytes = Buffer.byteLength(text, 'utf8');
  if (bytes > WORK_PROFILE_MAX_BYTES) {
    return {
      ok: false,
      issues: [
        {
          code: 'PROFILE_TOO_LARGE',
          path: '(profile)',
          message: `profile is ${bytes} bytes, exceeding the ${WORK_PROFILE_MAX_BYTES} byte limit`,
        },
      ],
    };
  }

  let raw: unknown;
  try {
    raw = parseStrictJson(text);
  } catch (err) {
    if (err instanceof StrictJsonError) {
      return {
        ok: false,
        issues: [
          {
            code: err.kind === 'duplicate' ? 'DUPLICATE_KEY' : 'INVALID_JSON',
            path: '$',
            message: err.message,
          },
        ],
      };
    }
    return {
      ok: false,
      issues: [
        {
          code: 'INVALID_JSON',
          path: '$',
          message: err instanceof Error ? err.message : String(err),
        },
      ],
    };
  }

  const parsed = WorkProfileSchema.safeParse(raw);
  if (!parsed.success) {
    const issues: WorkProfileIssue[] = parsed.error.issues.map((issue) => {
      let message = issue.message;
      if (issue.code === 'unrecognized_keys') {
        const keys = (issue as { keys?: string[] }).keys ?? [];
        message = `Unrecognized key(s): ${keys.map((key) => `"${key}"`).join(', ')}`;
      }
      return {
        code: 'SCHEMA' as const,
        path: zodIssuePath(issue.path),
        message,
      };
    });
    return { ok: false, issues };
  }

  return { ok: true, profile: parsed.data };
}

/** Strict parse + schema validation; throws `WorkProfileValidationError`. */
export function parseWorkProfile(text: string): WorkProfile {
  const result = parseWorkProfileDetailed(text);
  if (!result.ok) throw new WorkProfileValidationError('', result.issues);
  return result.profile;
}

/** Options accepted by the create helper in tests and callers. */
export interface MinimalWorkProfileInput {
  name: string;
  purpose: string;
  files: string[];
  create: string[];
  checks: WorkProfile['checks'];
  tools?: WorkProfile['tools'];
}

/** Build a schema-valid profile object with version 1 filled in. */
export function createWorkProfile(input: MinimalWorkProfileInput): WorkProfile {
  const profile: WorkProfile = {
    version: WORK_PROFILE_VERSION,
    name: input.name,
    purpose: input.purpose,
    files: input.files,
    create: input.create,
    checks: input.checks,
  };
  if (input.tools) profile.tools = input.tools;
  return profile;
}
