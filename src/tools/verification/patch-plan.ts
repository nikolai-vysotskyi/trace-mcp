/**
 * Path validation and pure patch planning.
 *
 * A patch is never written directly while planning: every path is validated
 * against the pack's allowed set and the project root, every `files` entry and
 * `edits` replacement is resolved in memory, and only a fully validated plan is
 * handed to the isolated copy (and, on `apply_on_pass`, to the real workspace).
 */
import crypto from 'node:crypto';
import fs from 'node:fs';
import path from 'node:path';
import { protectedCheckKind } from './check-paths.js';
import {
  isAutomationPath,
  isRestrictedPackPath,
  isUnlistedPathEditable,
} from './pack-path-policy.js';
import type { PatchEdit, PatchSpec, TaskPack } from './types.js';

export interface PatchPlan {
  /** Sorted relative paths this patch touches. */
  changedFiles: string[];
  /** Final full content per touched path, keyed by normalized relative path. */
  writes: Map<string, string>;
}

export type PlanResult = { ok: true; plan: PatchPlan } | { ok: false; error: string };

export function sha256Hex(content: string): string {
  return crypto.createHash('sha256').update(content, 'utf8').digest('hex');
}

/**
 * Normalize a patch path to a forward-slash relative path, or null when it is
 * not a safe relative path. Rejects absolute paths (POSIX and Windows),
 * drive-letter paths, NUL bytes, and any `..` segment.
 */
export function normalizeRelPath(raw: unknown): string | null {
  if (typeof raw !== 'string') return null;
  if (raw.length === 0 || raw.length > 1024) return null;
  if (raw.includes('\0')) return null;
  if (raw.startsWith('/') || raw.startsWith('\\')) return null;
  if (/^[A-Za-z]:/.test(raw)) return null;
  const parts = raw.replace(/\\/g, '/').split('/');
  const out: string[] = [];
  for (const part of parts) {
    if (part === '' || part === '.') continue;
    if (part === '..') return null;
    out.push(part);
  }
  if (out.length === 0) return null;
  return out.join('/');
}

/**
 * Resolve a normalized relative path against `root`, returning the absolute
 * path only when it stays inside the root (defense in depth alongside the
 * `..`/absolute checks in {@link normalizeRelPath}).
 */
export function resolveInsideRoot(root: string, relPath: string): string | null {
  const resolvedRoot = path.resolve(root);
  const target = path.resolve(resolvedRoot, ...relPath.split('/'));
  if (target !== resolvedRoot && !target.startsWith(resolvedRoot + path.sep)) return null;
  return target;
}

export type ContainedPathResult =
  { ok: true; abs: string; viaSymlink: boolean } | { ok: false; error: string };

function isInsideRealRoot(realRoot: string, candidate: string): boolean {
  return candidate === realRoot || candidate.startsWith(realRoot + path.sep);
}

/**
 * Resolve a normalized relative path inside `root` and enforce containment on
 * the real filesystem: lexical escapes (`..`, outside root) are rejected, and
 * every existing path component is checked — a symlink whose realpath lands
 * outside the real root is rejected too. This closes the "path through a
 * symlinked parent" escape that a purely lexical check misses.
 */
export function resolveContainedPath(root: string, relPath: string): ContainedPathResult {
  const abs = resolveInsideRoot(root, relPath);
  if (!abs) return { ok: false, error: `path escapes project root: ${relPath}` };

  let realRoot: string;
  try {
    realRoot = fs.realpathSync(root);
  } catch {
    realRoot = path.resolve(root);
  }

  let current = path.resolve(root);
  let viaSymlink = false;
  for (const part of relPath.split('/')) {
    current = path.join(current, part);
    let st: fs.Stats;
    try {
      st = fs.lstatSync(current);
    } catch {
      break; // remaining components do not exist yet
    }
    if (!st.isSymbolicLink()) continue;
    viaSymlink = true;
    let real: string;
    try {
      real = fs.realpathSync(current);
    } catch {
      // Dangling symlink: cannot prove where it points.
      return { ok: false, error: `path escapes project root: ${relPath}` };
    }
    if (!isInsideRealRoot(realRoot, real)) {
      return { ok: false, error: `path escapes project root: ${relPath}` };
    }
  }
  return { ok: true, abs, viaSymlink };
}

export type WriteTargetResult = { ok: true; abs: string } | { ok: false; error: string };

/**
 * Validate a write destination: it must be contained by `root` on the real
 * filesystem (see {@link resolveContainedPath}), must not traverse any symlink
 * (parent or target), and must not be an existing directory.
 */
export function validateWriteTarget(root: string, relPath: string): WriteTargetResult {
  const contained = resolveContainedPath(root, relPath);
  if (!contained.ok) return contained;
  if (contained.viaSymlink) {
    return { ok: false, error: `refusing to write through symlink: ${relPath}` };
  }
  try {
    const st = fs.lstatSync(contained.abs);
    if (st.isSymbolicLink()) {
      return { ok: false, error: `refusing to write through symlink: ${relPath}` };
    }
    if (st.isDirectory()) {
      return { ok: false, error: `refusing to overwrite directory: ${relPath}` };
    }
  } catch {
    /* does not exist yet — fine */
  }
  return { ok: true, abs: contained.abs };
}

/** Allowed paths for a pack: every `files[].path` plus optional explicit lists. */
export function allowedPathsFor(pack: TaskPack): Set<string> {
  const allowed = new Set<string>();
  const add = (raw: unknown): void => {
    const norm = normalizeRelPath(raw);
    if (norm) allowed.add(norm);
  };
  if (Array.isArray(pack.files)) {
    for (const f of pack.files) add(f?.path);
  }
  if (Array.isArray(pack.allowedPaths)) {
    for (const p of pack.allowedPaths) add(p);
  }
  const snake = (pack as Record<string, unknown>).allowed_paths;
  if (Array.isArray(snake)) {
    for (const p of snake) add(p);
  }
  // Create-mode packs allow any safe new path under the project root (see
  // validatePatch); edit/understand packs stay strict allowlists.
  if (String(pack.mode ?? '').toLowerCase() === 'create') allowed.add('*');
  return allowed;
}

function pathDeniedReason(
  opts: ValidatePatchOptions,
  norm: string,
  isEdit: boolean,
): string | null {
  if (norm.split('/').some((part) => part.toLowerCase() === '.git')) {
    return `path not allowed: ${norm}`;
  }
  // Keep the historical "path not allowed" error for credential/env paths.
  if (isRestrictedPackPath(norm) && !opts.allowed.has(norm)) {
    return `path not allowed: ${norm}`;
  }
  // Dot-paths (agent settings, hooks, CI, editor config) are never created or
  // rewritten by a delegated patch, even under a create-mode wildcard.
  if (isAutomationPath(norm)) {
    return `path not allowed (automation dot-path): ${norm}`;
  }
  // A pack listing a check/test/config file only exposes it as read-only
  // context; changing the checks must be a human decision.
  const protectedKind = protectedCheckKind(norm, opts.protectedPaths);
  if (protectedKind) {
    const isCreate = (opts.mode ?? '').toLowerCase() === 'create';
    const abs = resolveInsideRoot(opts.root, norm);
    let exists = false;
    if (abs) {
      try {
        fs.lstatSync(abs);
        exists = true;
      } catch {
        exists = false;
      }
    }
    const scaffoldInCreate = protectedKind === 'manifest' && isCreate && !isEdit && !exists;
    if (!scaffoldInCreate) {
      return protectedKind === 'manifest'
        ? `path defines the project checks and is read-only: ${norm}`
        : `path defines the checks and is read-only: ${norm}`;
    }
  }
  if (opts.allowed.has(norm)) return null;
  if (opts.anyProjectFile && isUnlistedPathEditable(norm)) {
    // An exact edit proves the caller has seen the text it replaces.
    if (isEdit) return null;
  } else if (!opts.allowed.has('*') || isRestrictedPackPath(norm)) {
    return `path not allowed: ${norm}`;
  }
  const contained = resolveContainedPath(opts.root, norm);
  // Let the explicit containment check below report escapes/symlink issues.
  if (!contained.ok) return null;
  // A wildcard only covers *new* files; existing unlisted files stay denied.
  try {
    fs.lstatSync(contained.abs);
    return `path not allowed: ${norm}`;
  } catch {
    return null;
  }
}

export interface ValidatePatchOptions {
  root: string;
  allowed: Set<string>;
  /** Also accept exact edits to unlisted source files, and new source files. */
  anyProjectFile?: boolean;
  /** Literal/glob paths from check commands and `verify.protected_paths`. */
  protectedPaths?: ReadonlySet<string> | readonly string[];
  /** Pack mode; create mode may create new manifest files for the first time. */
  mode?: string;
}

type ValidatedPatch = {
  files: Array<[string, string]>;
  edits: Array<{ file: string; old: string; new: string }>;
};

/** Structural validation of the patch + path allowlist. */
export function validatePatch(
  patch: unknown,
  opts: ValidatePatchOptions,
): { ok: true; value: ValidatedPatch } | { ok: false; error: string } {
  if (!patch || typeof patch !== 'object' || Array.isArray(patch)) {
    return { ok: false, error: 'invalid patch: expected an object with files/edits' };
  }
  const raw = patch as Record<string, unknown>;
  const files: Array<[string, string]> = [];
  const edits: Array<{ file: string; old: string; new: string }> = [];

  if (raw.files !== undefined) {
    if (!raw.files || typeof raw.files !== 'object' || Array.isArray(raw.files)) {
      return { ok: false, error: 'invalid patch: files must be an object of path -> content' };
    }
    for (const [rawPath, content] of Object.entries(raw.files as Record<string, unknown>)) {
      if (typeof content !== 'string') {
        return { ok: false, error: `invalid patch: files["${rawPath}"] must be a string` };
      }
      const norm = normalizeRelPath(rawPath);
      if (!norm) return { ok: false, error: `invalid path: ${rawPath}` };
      const denied = pathDeniedReason(opts, norm, false);
      if (denied) {
        return { ok: false, error: denied.replace(norm, () => rawPath) };
      }
      const contained = resolveContainedPath(opts.root, norm);
      if (!contained.ok) return { ok: false, error: `path escapes project root: ${rawPath}` };
      files.push([norm, content]);
    }
  }

  if (raw.edits !== undefined) {
    if (!Array.isArray(raw.edits)) {
      return { ok: false, error: 'invalid patch: edits must be an array' };
    }
    for (const item of raw.edits) {
      if (!item || typeof item !== 'object' || Array.isArray(item)) {
        return { ok: false, error: 'invalid patch: each edit must be {file, old, new}' };
      }
      const e = item as Record<string, unknown>;
      const norm = normalizeRelPath(e.file);
      if (!norm) return { ok: false, error: `invalid path: ${String(e.file)}` };
      const denied = pathDeniedReason(opts, norm, true);
      if (denied) {
        return { ok: false, error: denied.replace(norm, () => String(e.file)) };
      }
      const contained = resolveContainedPath(opts.root, norm);
      if (!contained.ok) {
        return { ok: false, error: `path escapes project root: ${String(e.file)}` };
      }
      if (typeof e.old !== 'string' || typeof e.new !== 'string') {
        return { ok: false, error: `invalid patch: edit for ${norm} needs string old/new` };
      }
      if (e.old.length === 0) {
        return { ok: false, error: `edit failed for ${norm}: old string must not be empty` };
      }
      edits.push({ file: norm, old: e.old, new: e.new });
    }
  }

  return { ok: true, value: { files, edits } };
}

/**
 * Plan the full result of a patch in memory.
 *
 * `preImages` maps normalized relative path -> current file content (`null`
 * when the file does not exist). `files` writes are applied first; `edits` then
 * operate on the resulting content (a file written by `files` is its own
 * pre-image). Every `old` must occur exactly once, otherwise the plan fails
 * with a compact error and nothing is written.
 */
export function planPatch(
  preImages: Map<string, string | null>,
  patch: unknown,
  opts: ValidatePatchOptions,
): PlanResult {
  const validated = validatePatch(patch, opts);
  if (!validated.ok) return validated;

  const writes = new Map<string, string>();
  for (const [file, content] of validated.value.files) {
    writes.set(file, content);
  }

  for (const edit of validated.value.edits) {
    const current = writes.has(edit.file)
      ? (writes.get(edit.file) as string)
      : preImages.get(edit.file);
    if (current === null || current === undefined) {
      return { ok: false, error: `file not found: ${edit.file}` };
    }
    // Agents write "\n"; match the file's own line endings.
    const crlf =
      !current.includes(edit.old) && current.includes('\r\n') && !edit.old.includes('\r');
    const eol = (text: string) => (crlf ? text.replace(/\r?\n/g, '\r\n') : text);
    const needle = eol(edit.old);
    const count = current.split(needle).length - 1;
    if (count === 0) {
      return { ok: false, error: `edit failed for ${edit.file}: old string not found` };
    }
    if (count > 1) {
      return { ok: false, error: `edit failed for ${edit.file}: old string occurs ${count} times` };
    }
    const first = current.indexOf(needle);
    const next = current.slice(0, first) + eol(edit.new) + current.slice(first + needle.length);
    writes.set(edit.file, next);
  }

  return {
    ok: true,
    plan: { changedFiles: [...writes.keys()].sort(), writes },
  };
}

/** Paths a patch touches, for reading pre-images before planning. */
export function touchedPaths(patch: PatchSpec | unknown): string[] {
  const out = new Set<string>();
  if (!patch || typeof patch !== 'object' || Array.isArray(patch)) return [];
  const raw = patch as Record<string, unknown>;
  if (raw.files && typeof raw.files === 'object' && !Array.isArray(raw.files)) {
    for (const p of Object.keys(raw.files as Record<string, unknown>)) {
      const norm = normalizeRelPath(p);
      if (norm) out.add(norm);
    }
  }
  if (Array.isArray(raw.edits)) {
    for (const e of raw.edits) {
      const norm = normalizeRelPath((e as PatchEdit | undefined)?.file);
      if (norm) out.add(norm);
    }
  }
  return [...out];
}
