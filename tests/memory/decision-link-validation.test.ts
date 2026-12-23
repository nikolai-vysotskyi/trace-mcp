/**
 * Decision code-link validation tests (Wave 5).
 *
 * Covers the cheap deterministic link layer that runs without git:
 *   - `unlinked`       — no symbol/file anchor (not stale)
 *   - `ok`             — file exists inside the project root
 *   - `path_escape`    — relative/absolute target outside the project root
 *   - `file_missing`   — anchored file absent while the project root exists
 *   - `invalid_symbol` / `invalid_path` — control characters in anchors
 *   - forwarded annotations (`verification` / `stale`)
 *   - fail-open when the project root itself does not exist
 */
import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import {
  validateDecisionCodeLink,
  validateDecisionCodeLinks,
} from '../../src/memory/decision-link-validation.js';
import type { DecisionRow } from '../../src/memory/decision-types.js';

describe('validateDecisionCodeLink', () => {
  let root: string;

  beforeAll(() => {
    root = fs.mkdtempSync(path.join(os.tmpdir(), 'decision-link-'));
    fs.mkdirSync(path.join(root, 'src', 'auth'), { recursive: true });
    fs.writeFileSync(
      path.join(root, 'src', 'auth', 'provider.ts'),
      'export class AuthProvider {}\n',
      'utf8',
    );
    // Directory whose name legitimately begins with two dots.
    fs.mkdirSync(path.join(root, '..hidden'), { recursive: true });
    fs.writeFileSync(path.join(root, '..hidden', 'file.ts'), 'export const x = 1;\n', 'utf8');
  });

  afterAll(() => {
    fs.rmSync(root, { recursive: true, force: true });
  });

  const row = (
    overrides: Partial<DecisionRow> & { verification?: string; stale?: boolean } = {},
  ): DecisionRow & { verification?: string; stale?: boolean } => ({
    id: 1,
    title: 'Use Clerk for auth',
    content: 'We use Clerk for authentication because it ships hosted sign-in flows.',
    type: 'tech_choice',
    project_root: root,
    service_name: null,
    symbol_id: null,
    file_path: null,
    tags: null,
    valid_from: '2026-01-01T00:00:00.000Z',
    valid_until: null,
    session_id: null,
    source: 'manual',
    confidence: 1,
    git_branch: null,
    review_status: null,
    created_at: '2026-01-01T00:00:00.000Z',
    updated_at: null,
    hit_count: 0,
    last_hit_at: null,
    ...overrides,
  });

  it('reports unlinked rows as anchored=false and not stale', () => {
    const res = validateDecisionCodeLink(row(), { projectRoot: root });
    expect(res.status).toBe('unlinked');
    expect(res.anchored).toBe(false);
    expect(res.stale).toBe(false);
    expect(res.reasons).toEqual([]);
  });

  it('reports an existing relative file inside the root as ok', () => {
    const res = validateDecisionCodeLink(row({ file_path: 'src/auth/provider.ts' }), {
      projectRoot: root,
    });
    expect(res.status).toBe('ok');
    expect(res.anchored).toBe(true);
    expect(res.stale).toBe(false);
  });

  it('accepts an absolute path that resolves inside the root', () => {
    const abs = path.join(root, 'src', 'auth', 'provider.ts');
    const res = validateDecisionCodeLink(row({ file_path: abs }), { projectRoot: root });
    expect(res.status).toBe('ok');
    expect(res.stale).toBe(false);
  });

  it('flags relative parent traversal as path_escape', () => {
    const res = validateDecisionCodeLink(row({ file_path: '../outside/secret.ts' }), {
      projectRoot: root,
    });
    expect(res.status).toBe('path_escape');
    expect(res.stale).toBe(true);
    expect(res.reasons).toContain('path_escape');
  });

  it('flags an absolute path outside the root as path_escape', () => {
    const res = validateDecisionCodeLink(
      row({ file_path: path.join(os.tmpdir(), 'somewhere-else', 'file.ts') }),
      { projectRoot: root },
    );
    expect(res.status).toBe('path_escape');
    expect(res.stale).toBe(true);
  });

  it('flags a relative path with no root to resolve against as path_escape', () => {
    const res = validateDecisionCodeLink(row({ project_root: '', file_path: '../escape.ts' }), {
      checkFilesystem: false,
    });
    expect(res.status).toBe('path_escape');
    expect(res.stale).toBe(true);
  });

  it('treats an in-root "..hidden" directory name as a normal path', () => {
    const res = validateDecisionCodeLink(row({ file_path: '..hidden/file.ts' }), {
      projectRoot: root,
    });
    expect(res.status).toBe('ok');
    expect(res.stale).toBe(false);
  });

  it('does not flag a normalized in-tree path when no root is available', () => {
    const res = validateDecisionCodeLink(
      row({ project_root: '', file_path: 'src/../lib/config.ts' }),
      { checkFilesystem: false },
    );
    expect(res.status).toBe('ok');
    expect(res.stale).toBe(false);
  });

  it('fails open on a non-ENOENT filesystem error (permission) instead of file_missing', () => {
    if (typeof process.getuid === 'function' && process.getuid() === 0) return; // root bypasses chmod
    const locked = path.join(root, 'locked');
    fs.mkdirSync(locked, { recursive: true });
    fs.writeFileSync(path.join(locked, 'file.ts'), 'export const y = 2;\n', 'utf8');
    fs.chmodSync(locked, 0o000);
    try {
      const res = validateDecisionCodeLink(row({ file_path: 'locked/file.ts' }), {
        projectRoot: root,
      });
      expect(res.status).toBe('ok');
      expect(res.stale).toBe(false);
    } finally {
      fs.chmodSync(locked, 0o755);
    }
  });

  it('reports file_missing when the root exists but the linked file is gone', () => {
    const res = validateDecisionCodeLink(row({ file_path: 'src/does/not/exist.ts' }), {
      projectRoot: root,
    });
    expect(res.status).toBe('file_missing');
    expect(res.stale).toBe(true);
    expect(res.reasons).toContain('file_missing');
  });

  it('fails open when the project root itself does not exist', () => {
    const ghostRoot = path.join(os.tmpdir(), `decision-link-missing-${Date.now()}`);
    const res = validateDecisionCodeLink(
      row({ project_root: ghostRoot, file_path: 'src/does/not/exist.ts' }),
      { projectRoot: ghostRoot },
    );
    // No root to stat → cannot prove the file is missing → ok, not stale.
    expect(res.status).toBe('ok');
    expect(res.stale).toBe(false);
  });

  it('flags a control character in symbol_id as invalid_symbol', () => {
    const res = validateDecisionCodeLink(
      row({ symbol_id: 'src/auth/provider.ts::AuthProvider\n#class' }),
      { projectRoot: root, checkFilesystem: false },
    );
    expect(res.status).toBe('invalid_symbol');
    expect(res.stale).toBe(true);
    expect(res.reasons).toContain('invalid_symbol');
  });

  it('flags a control character in file_path as invalid_path', () => {
    const res = validateDecisionCodeLink(row({ file_path: 'src/auth/\tprovider.ts' }), {
      projectRoot: root,
      checkFilesystem: false,
    });
    expect(res.status).toBe('invalid_path');
    expect(res.stale).toBe(true);
    expect(res.reasons).toContain('invalid_path');
  });

  it('forwards pre-computed verification annotations', () => {
    const missing = validateDecisionCodeLink(
      row({ symbol_id: 'src/auth/provider.ts::Gone#class', verification: 'symbol_missing' }),
      { projectRoot: root, checkFilesystem: false },
    );
    expect(missing.status).toBe('symbol_missing');
    expect(missing.stale).toBe(true);
    expect(missing.reasons).toContain('symbol_missing');

    const changed = validateDecisionCodeLink(
      row({ symbol_id: 'src/auth/provider.ts::AuthProvider#class', verification: 'code_changed' }),
      { projectRoot: root, checkFilesystem: false },
    );
    expect(changed.status).toBe('code_changed');
    expect(changed.stale).toBe(true);

    const staleFlag = validateDecisionCodeLink(row({ stale: true }), { projectRoot: root });
    expect(staleFlag.status).toBe('code_changed');
    expect(staleFlag.stale).toBe(true);
  });

  it('picks the most severe issue when several apply', () => {
    const res = validateDecisionCodeLink(
      row({
        symbol_id: 'src/auth/provider.ts::AuthProvider\n#class',
        file_path: 'src/missing.ts',
      }),
      { projectRoot: root },
    );
    expect(res.stale).toBe(true);
    expect(res.reasons).toEqual(expect.arrayContaining(['invalid_symbol', 'file_missing']));
    expect(res.status).toBe('invalid_symbol'); // severity 3 > file_missing 2
  });

  it('batch wrapper preserves input order', () => {
    const results = validateDecisionCodeLinks(
      [
        row({ file_path: 'src/auth/provider.ts' }),
        row({ file_path: 'src/does/not/exist.ts' }),
        row(),
      ],
      { projectRoot: root },
    );
    expect(results.map((r) => r.status)).toEqual(['ok', 'file_missing', 'unlinked']);
  });
});
