import fs from 'node:fs';
import os from 'node:os';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { sha256Hex } from '../../src/workflow/files.js';
import {
  computeProfileHash,
  loadWorkProfile,
  validateWorkProfile,
} from '../../src/workflow/profile-validator.js';
import { parseLsFilesOutput, resolveGitWorktreeRoot } from '../../src/workflow/worktree.js';
import { parseWorkProfile } from '../../src/workflow/profile-schema.js';
import {
  canonical,
  commitFiles,
  createRepo,
  DEFAULT_PROFILE_PATH,
  expectProfileError,
  git,
  issueCodes,
  removeRepo,
  SHOP_FILES,
  shopProfile,
  symlink,
  writeFile,
  writeProfile,
} from './helpers.js';

const cleanups: string[] = [];

function repo(files: Record<string, string> = SHOP_FILES): string {
  const dir = createRepo(files);
  cleanups.push(dir);
  return dir;
}

function tempDir(prefix: string): string {
  const dir = canonical(fs.mkdtempSync(path.join(os.tmpdir(), prefix)));
  cleanups.push(dir);
  return dir;
}

afterEach(() => {
  while (cleanups.length > 0) {
    const dir = cleanups.pop();
    if (dir) removeRepo(dir);
  }
});

describe('loadWorkProfile against a git worktree', () => {
  it('loads and validates the tracked shop profile with exact file metadata', () => {
    const root = repo();
    writeProfile(root, shopProfile());

    const loaded = loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH });
    expect(loaded.root).toBe(canonical(root));
    expect(loaded.profilePath).toBe(DEFAULT_PROFILE_PATH);
    expect(loaded.profile.name).toBe('shop');
    expect(loaded.profileHash).toMatch(/^[a-f0-9]{64}$/);
    expect(loaded.profileHash).toBe(computeProfileHash(loaded.profile));
    expect(loaded.profileFileHash).toBe(
      sha256Hex(fs.readFileSync(path.join(root, DEFAULT_PROFILE_PATH), 'utf8')),
    );

    expect(loaded.files.map((file) => file.path)).toEqual([
      'src/price.ts',
      'src/cart.ts',
      'src/other.ts',
    ]);
    const price = loaded.files[0];
    expect(price).toBeDefined();
    expect(price?.mode).toBe('100644');
    expect(price?.sha256).toBe(sha256Hex(SHOP_FILES['src/price.ts'] as string));
    expect(price?.blob).toMatch(/^[a-f0-9]{40}$/);
    expect(price?.bytes).toBe(Buffer.byteLength(SHOP_FILES['src/price.ts'] as string, 'utf8'));
    expect(price?.lines).toBe((SHOP_FILES['src/price.ts'] as string).split('\n').length - 1);

    expect(loaded.create).toEqual([{ path: 'src/total.ts', parent: 'src' }]);
    expect(loaded.frozenPaths).toEqual([{ path: 'check.mjs', check: 'units' }]);
  });

  it('resolves the worktree top-level when root is a subdirectory', () => {
    const root = repo();
    writeProfile(root, shopProfile());
    const loaded = loadWorkProfile({
      root: path.join(root, 'src'),
      profilePath: DEFAULT_PROFILE_PATH,
    });
    expect(loaded.root).toBe(canonical(root));
  });

  it('rejects a directory that is not inside a git worktree', () => {
    const outside = tempDir('trace-workflow-norepo-');
    const missing = path.join(outside, 'missing');

    const err = expectProfileError(() =>
      loadWorkProfile({ root: outside, profilePath: DEFAULT_PROFILE_PATH }),
    );
    expect(err.issues).toEqual([
      {
        code: 'NOT_A_REPOSITORY',
        path: '(root)',
        message: `not inside a git work tree: ${outside}`,
      },
    ]);
    expect(err.message).toContain('Invalid work profile');
    expect(err.message).toContain('not inside a git work tree');

    const missingErr = expectProfileError(() =>
      loadWorkProfile({ root: missing, profilePath: DEFAULT_PROFILE_PATH }),
    );
    expect(issueCodes(missingErr)).toEqual(['NOT_A_REPOSITORY']);
  });

  it('rejects a missing profile and an untracked profile', () => {
    const root = repo();
    const missing = expectProfileError(() =>
      loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH }),
    );
    expect(issueCodes(missing)).toEqual(['UNTRACKED_PROFILE']);
    expect(missing.message).toContain(`profile file does not exist: ${DEFAULT_PROFILE_PATH}`);

    writeProfile(root, shopProfile(), DEFAULT_PROFILE_PATH, { commit: false });
    const untracked = expectProfileError(() =>
      loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH }),
    );
    expect(issueCodes(untracked)).toEqual(['UNTRACKED_PROFILE']);
    expect(untracked.message).toContain('profile must be a tracked regular file');
  });

  it.each(['../outside.json', '/etc/passwd', 'work-profiles/../shop.json'])(
    'rejects an unsafe profile path %j before touching disk',
    (profilePath) => {
      const root = repo();
      const err = expectProfileError(() => loadWorkProfile({ root, profilePath }));
      expect(err.issues).toHaveLength(1);
      expect(err.issues[0]?.path).toBe('(profile)');
      expect(['TRAVERSAL', 'PATH']).toContain(err.issues[0]?.code);
    },
  );

  it('rejects a symlinked profile file and a symlinked profile directory', () => {
    const root = repo();
    writeProfile(root, shopProfile(), 'work-profiles/real.json');
    symlink(root, 'work-profiles/shop.json', 'real.json', 'file');
    git(root, 'add', '--', 'work-profiles/shop.json');
    git(root, 'commit', '-q', '--no-gpg-sign', '-m', 'symlink profile');

    const linkErr = expectProfileError(() =>
      loadWorkProfile({ root, profilePath: 'work-profiles/shop.json' }),
    );
    expect(issueCodes(linkErr)).toEqual(['SYMLINK']);
    expect(linkErr.message).toContain('profile file is a symlink: work-profiles/shop.json');

    const outside = tempDir('trace-workflow-outside-');
    writeFile(outside, 'shop.json', `${JSON.stringify(shopProfile(), null, 2)}\n`);
    symlink(root, 'profiles', outside, 'dir');
    const dirErr = expectProfileError(() =>
      loadWorkProfile({ root, profilePath: 'profiles/shop.json' }),
    );
    expect(issueCodes(dirErr)).toEqual(['SYMLINK']);
    expect(dirErr.message).toContain('symlink in profile path is not allowed: profiles');
  });

  it('enforces the profile byte ceiling', () => {
    const root = repo();
    writeProfile(root, shopProfile());
    const err = expectProfileError(() =>
      loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH, maxBytes: 10 }),
    );
    expect(issueCodes(err)).toEqual(['PROFILE_TOO_LARGE']);
    expect(err.message).toContain('exceeding the 10 byte limit');
  });

  it('rejects untracked, missing, and symlinked allowed files with every issue', () => {
    const outside = tempDir('trace-workflow-outside-');
    writeFile(outside, 'secret.ts', 'export const secret = 1;\n');
    const root = repo();
    writeFile(root, 'src/untracked.ts', 'export const untracked = 1;\n');
    symlink(root, 'src/link.ts', path.join(outside, 'secret.ts'), 'file');
    git(root, 'add', '--', 'src/link.ts');
    const profile = shopProfile({
      files: [
        'src/price.ts',
        'src/untracked.ts',
        'src/ghost.ts',
        'src/link.ts',
        'src/not-dir/inside.ts',
      ],
    });
    writeProfile(root, profile);

    const err = expectProfileError(() =>
      loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH }),
    );
    expect(err.message).toMatch(/^Invalid work profile "shop": /);
    const codes = issueCodes(err);
    expect(codes).toContain('NOT_TRACKED');
    expect(codes).toContain('MISSING');
    expect(codes).toContain('SYMLINK_FILE');

    const at = (p: string) => err.issues.filter((issue) => issue.path === p);
    expect(at('files.1').map((i) => i.code)).toEqual(['NOT_TRACKED']);
    expect(at('files.1')[0]?.message).toBe('file is not tracked by git: src/untracked.ts');
    expect(at('files.2').map((i) => i.code)).toEqual(['NOT_TRACKED', 'MISSING']);
    expect(at('files.3').some((i) => i.code === 'SYMLINK_FILE')).toBe(true);
    expect(at('files.3').some((i) => i.message.includes('tracked symlink'))).toBe(true);
    expect(at('files.4').map((i) => i.code)).toEqual(['NOT_TRACKED', 'MISSING']);
    // Issue ordering is deterministic: profile, semantics, self-edit, files, create.
    const filePaths = err.issues.filter((i) => i.path.startsWith('files.')).map((i) => i.path);
    expect(filePaths).toEqual(
      [...filePaths].sort((a, b) => {
        const ai = Number(a.split('.')[1]);
        const bi = Number(b.split('.')[1]);
        return ai - bi;
      }),
    );
  });

  it('rejects a symlinked parent directory on an allowed file path', () => {
    const outside = tempDir('trace-workflow-outside-');
    writeFile(outside, 'a.ts', 'export const a = 1;\n');
    const root = repo();
    symlink(root, 'linked', outside, 'dir');
    writeProfile(root, shopProfile({ files: ['src/price.ts', 'linked/a.ts'], create: [] }));

    const err = expectProfileError(() =>
      loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH }),
    );
    const linkIssues = err.issues.filter(
      (issue) => issue.path === 'files.1' && issue.code === 'SYMLINK',
    );
    expect(linkIssues.length).toBeGreaterThan(0);
    expect(linkIssues[0]?.message).toBe('symlink in path is not allowed: linked');
  });

  it('validates create paths: tracked, existing, ignored, missing/untracked parents', () => {
    const root = repo();
    writeFile(root, 'src/untracked.ts', 'export const u = 1;\n'); // untracked, exists
    fs.mkdirSync(path.join(root, 'untracked-dir')); // untracked empty dir
    writeProfile(
      root,
      shopProfile({
        files: ['src/price.ts'],
        create: [
          'src/total.ts',
          'src/other.ts', // tracked
          'src/untracked.ts', // exists on disk, untracked
          'ignored.ts', // matches .gitignore, absent on disk
          'missing/new.ts', // parent does not exist
          'untracked-dir/new.ts', // parent exists but is not tracked
        ],
      }),
    );

    const err = expectProfileError(() =>
      loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH }),
    );
    const at = (p: string) => err.issues.filter((issue) => issue.path === p);
    expect(at('create.0')).toEqual([]);
    expect(at('create.1').map((i) => i.code)).toEqual(['CREATE_TRACKED']);
    expect(at('create.1')[0]?.message).toBe('create path is already tracked: src/other.ts');
    expect(at('create.2').map((i) => i.code)).toEqual(['CREATE_EXISTS']);
    expect(at('create.2')[0]?.message).toBe('create path already exists on disk: src/untracked.ts');
    expect(at('create.3').map((i) => i.code)).toEqual(['CREATE_IGNORED']);
    expect(at('create.3')[0]?.message).toBe('create path is ignored by .gitignore: ignored.ts');
    expect(at('create.4').map((i) => i.code)).toEqual(['CREATE_PARENT']);
    expect(at('create.4')[0]?.message).toBe('parent directory does not exist: missing');
    expect(at('create.5').map((i) => i.code)).toEqual(['CREATE_PARENT']);
    expect(at('create.5')[0]?.message).toBe(
      'parent directory is not tracked by git: untracked-dir',
    );
  });

  it('rejects create path case collisions with tracked paths', () => {
    const root = repo({ ...SHOP_FILES, 'src/Widget.ts': 'export const widget = 1;\n' });
    writeProfile(root, shopProfile({ files: ['src/price.ts'], create: ['src/widget.ts'] }));
    const err = expectProfileError(() =>
      loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH }),
    );
    const tracked = err.issues.find(
      (issue) => issue.path === 'create.0' && issue.code === 'CREATE_TRACKED',
    );
    expect(tracked?.message).toBe(
      'create path collides with tracked path "src/Widget.ts" (case-insensitive): src/widget.ts',
    );
  });

  it('rejects a symlinked create parent that escapes the worktree', () => {
    const outside = tempDir('trace-workflow-outside-');
    const root = repo();
    symlink(root, 'linked', outside, 'dir');
    writeProfile(root, shopProfile({ files: ['src/price.ts'], create: ['linked/new.ts'] }));

    const err = expectProfileError(() =>
      loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH }),
    );
    const at = err.issues.filter((issue) => issue.path === 'create.0');
    expect(at.map((i) => i.code)).toEqual(['SYMLINK']);
    expect(at[0]?.message).toBe('symlink in path is not allowed: linked');
    expect(fs.existsSync(path.join(outside, 'new.ts'))).toBe(false);
  });

  it('prevents a profile from editing or creating itself', () => {
    const root = repo();
    const profile = shopProfile({
      files: ['src/price.ts', 'profile.json'],
      create: ['profile.json'],
    });
    writeProfile(root, profile, 'profile.json');

    const err = expectProfileError(() => loadWorkProfile({ root, profilePath: 'profile.json' }));
    const selfEdits = err.issues.filter((issue) => issue.code === 'SELF_EDIT');
    expect(selfEdits.map((i) => i.path)).toEqual(['files.1', 'create.0']);
    expect(selfEdits[0]?.message).toBe('profile may not edit itself: profile.json');
    expect(selfEdits[1]?.message).toBe('profile may not create itself: profile.json');
  });

  it('rejects a hidden profile path listed as an editable file', () => {
    const root = repo();
    const hiddenPath = '.trace-mcp/work-profiles/shop.json';
    writeProfile(
      root,
      shopProfile({ files: ['src/price.ts', hiddenPath], create: [] }),
      hiddenPath,
    );
    const err = expectProfileError(() => loadWorkProfile({ root, profilePath: hiddenPath }));
    const issue = err.issues.find((i) => i.path === 'files.1');
    expect(issue?.code).toBe('PATH');
    expect(issue?.message).toContain('hidden path segments are not allowed');
  });

  it('freezes tracked files named by check argv against edits', () => {
    const root = repo();
    writeProfile(
      root,
      shopProfile({
        files: ['src/price.ts', 'check.mjs'],
        create: [],
        checks: [{ name: 'units', slot: 'test', argv: ['node', './check.mjs'], timeoutMs: 5000 }],
      }),
    );
    const err = expectProfileError(() =>
      loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH }),
    );
    const frozen = err.issues.find((i) => i.path === 'files.1' && i.code === 'CHECK_FROZEN');
    expect(frozen?.message).toBe(
      'path "check.mjs" is referenced by check "units" and cannot be edited',
    );
  });

  it('accepts an executable tracked file (git mode 100755)', () => {
    const root = repo();
    writeFile(root, 'scripts/run.mjs', 'console.log("run");\n');
    // Stage the executable bit through the index rather than the filesystem:
    // `core.fileMode` is false on Windows, where `chmod` does not survive
    // `git add` and the entry stays 100644.
    git(root, 'add', '--', 'scripts/run.mjs');
    git(root, 'update-index', '--chmod=+x', '--', 'scripts/run.mjs');
    git(root, 'commit', '-q', '--no-gpg-sign', '-m', 'script');
    writeProfile(root, shopProfile({ files: ['src/price.ts', 'scripts/run.mjs'], create: [] }));
    const loaded = loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH });
    expect(loaded.files[1]?.mode).toBe('100755');
  });

  it('accepts an empty create list and a profile at the worktree root', () => {
    const root = repo();
    writeProfile(root, shopProfile({ create: [] }), 'shop.json');
    const loaded = loadWorkProfile({ root, profilePath: 'shop.json' });
    expect(loaded.create).toEqual([]);
    expect(loaded.profilePath).toBe('shop.json');
  });

  it('validateWorkProfile reports non-repository roots and bad profile paths', () => {
    const outside = tempDir('trace-workflow-norepo-');
    const parsed = parseWorkProfile(JSON.stringify(shopProfile()));
    const noRepo = expectProfileError(() =>
      validateWorkProfile(parsed, { root: outside, profilePath: DEFAULT_PROFILE_PATH }),
    );
    expect(issueCodes(noRepo)).toEqual(['NOT_A_REPOSITORY']);

    const root = repo();
    const badPath = expectProfileError(() =>
      validateWorkProfile(parsed, { root, profilePath: '../evil.json' }),
    );
    expect(issueCodes(badPath)).toEqual(['TRAVERSAL']);
    expect(badPath.issues[0]?.path).toBe('(profile)');
  });

  it('ignores redirected GIT_DIR / GIT_WORK_TREE / GIT_INDEX_FILE variables', () => {
    const root = repo();
    writeProfile(root, shopProfile());
    const other = repo({ 'README.md': 'other repo\n' });
    const saved = {
      GIT_DIR: process.env.GIT_DIR,
      GIT_WORK_TREE: process.env.GIT_WORK_TREE,
      GIT_INDEX_FILE: process.env.GIT_INDEX_FILE,
    };
    process.env.GIT_DIR = path.join(other, '.git');
    process.env.GIT_WORK_TREE = other;
    process.env.GIT_INDEX_FILE = path.join(other, '.git', 'index');
    try {
      const loaded = loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH });
      expect(loaded.root).toBe(canonical(root));
      expect(loaded.files).toHaveLength(3);
    } finally {
      for (const [key, value] of Object.entries(saved)) {
        if (value === undefined) delete process.env[key];
        else process.env[key] = value;
      }
    }
  });

  it('tracks profile file hash changes independently of parsed-profile hash', () => {
    const root = repo();
    // Reordered keys / whitespace change the file hash but not canonical JSON.
    const profile = shopProfile();
    const pretty = `${JSON.stringify(profile, null, 2)}\n`;
    writeProfile(root, pretty);
    const first = loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH });

    const reordered = `{"name":${JSON.stringify(profile.name)},"version":1,"purpose":${JSON.stringify(
      profile.purpose,
    )},"files":${JSON.stringify(profile.files)},"create":${JSON.stringify(
      profile.create,
    )},"checks":${JSON.stringify(profile.checks)},"tools":${JSON.stringify(profile.tools)}}\n`;
    commitFiles(root, { [DEFAULT_PROFILE_PATH]: reordered }, 'reorder');
    const second = loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH });

    expect(second.profileHash).toBe(first.profileHash);
    expect(second.profileFileHash).not.toBe(first.profileFileHash);
  });
});

describe('worktree snapshot helpers', () => {
  it('parses NUL-delimited git ls-files -s output exactly', () => {
    const output = [
      '100644 aaaa 0\tsrc/a.ts',
      '100755 bbbb 0\tscripts/run me.sh',
      '120000 cccc 0\tlink',
      '100644 dddd 1\tconflict.ts',
      '100644 eeee 2\tconflict.ts',
      '100644 ffff 0\tdir/with space é.ts',
      '',
    ].join('\0');
    const entries = parseLsFilesOutput(output);
    expect(entries.get('src/a.ts')).toEqual([{ mode: '100644', blob: 'aaaa', stage: 0 }]);
    expect(entries.get('scripts/run me.sh')).toEqual([{ mode: '100755', blob: 'bbbb', stage: 0 }]);
    expect(entries.get('link')).toEqual([{ mode: '120000', blob: 'cccc', stage: 0 }]);
    expect(entries.get('conflict.ts')).toEqual([
      { mode: '100644', blob: 'dddd', stage: 1 },
      { mode: '100644', blob: 'eeee', stage: 2 },
    ]);
    expect(entries.get('dir/with space é.ts')).toEqual([
      { mode: '100644', blob: 'ffff', stage: 0 },
    ]);
  });

  it('resolveGitWorktreeRoot canonicalises the top-level and returns null outside git', () => {
    const root = repo();
    expect(resolveGitWorktreeRoot(root)).toBe(canonical(root));
    expect(resolveGitWorktreeRoot(path.join(root, 'src'))).toBe(canonical(root));
    const outside = tempDir('trace-workflow-norepo-');
    expect(resolveGitWorktreeRoot(outside)).toBeNull();
    expect(resolveGitWorktreeRoot(path.join(outside, 'nope'))).toBeNull();
    expect(resolveGitWorktreeRoot('')).toBeNull();
  });
});
