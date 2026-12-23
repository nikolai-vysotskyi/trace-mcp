import fs from 'node:fs';
import path from 'node:path';
import { afterEach, describe, expect, it } from 'vitest';
import { canonicalJson } from '../../src/tools/_common/canonical-json.js';
import { createTestStore } from '../test-utils.js';
import { estimateTokensAccurate } from '../../src/utils/token-counter.js';
import { sha256Hex, sliceExactLines } from '../../src/workflow/files.js';
import {
  loadWorkProfile,
  type ValidatedWorkProfile,
} from '../../src/workflow/profile-validator.js';
import {
  buildContextSelection,
  buildWholeProfileSelection,
  goalTerms,
} from '../../src/workflow/selection.js';
import {
  CART_FILE,
  commitFiles,
  createRepo,
  DEFAULT_PROFILE_PATH,
  OTHER_FILE,
  PRICE_FILE,
  removeRepo,
  SHOP_FILES,
  SHOP_GOAL,
  shopProfile,
  symlink,
  writeProfile,
} from './helpers.js';

const cleanups: string[] = [];

function setup(
  profile = shopProfile(),
  extraFiles: Record<string, string> = {},
): {
  root: string;
  validated: ValidatedWorkProfile;
} {
  const root = createRepo({ ...SHOP_FILES, ...extraFiles });
  cleanups.push(root);
  writeProfile(root, profile);
  const validated = loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH });
  return { root, validated };
}

afterEach(() => {
  while (cleanups.length > 0) {
    const dir = cleanups.pop();
    if (dir) removeRepo(dir);
  }
});

function projection(selection: ReturnType<typeof buildContextSelection>) {
  return {
    strategy: selection.strategy,
    terms: selection.terms,
    indexUsed: selection.indexUsed,
    fallback: selection.fallback,
    omitted: selection.omitted,
    files: selection.files.map((file) => ({
      path: file.path,
      score: file.score,
      selection: file.selection,
      fallbackReason: file.fallbackReason ?? null,
      chunks: file.chunks.map((chunk) => ({
        startLine: chunk.startLine,
        endLine: chunk.endLine,
        reason: chunk.reason,
        why: chunk.why,
        symbolIds: chunk.symbolIds,
      })),
    })),
  };
}

function selectionBytesFor(): number {
  return (
    Buffer.byteLength(PRICE_FILE, 'utf8') +
    Buffer.byteLength(CART_FILE, 'utf8') +
    Buffer.byteLength(OTHER_FILE, 'utf8')
  );
}

describe('goalTerms', () => {
  it('splits camelCase and snake_case, drops stopwords, and preserves first-seen order', () => {
    expect(goalTerms(SHOP_GOAL)).toEqual(['calculate', 'total', 'rounding', 'price', 'module']);
    expect(goalTerms('Fix calculateTotal rounding in the price module')).toEqual(
      goalTerms(SHOP_GOAL),
    );
    expect(goalTerms('parse_user_profile parseUserProfile')).toEqual(['parse', 'user', 'profile']);
  });

  it('returns no terms for empty or stopword-only goals', () => {
    expect(goalTerms('')).toEqual([]);
    expect(goalTerms('  the and for with please just fix it  ')).toEqual([]);
  });

  it('keeps single CJK characters but drops single ASCII characters', () => {
    const cjk = goalTerms('修 价 修复价格 x y');
    expect(cjk).toContain('修');
    expect(cjk).toContain('价');
    expect(cjk).not.toContain('x');
    expect(cjk).not.toContain('y');
  });

  it('deduplicates and caps at 12 terms', () => {
    const words = Array.from({ length: 20 }, (_, i) => `term${String.fromCharCode(97 + i)}`);
    const terms = goalTerms(`${words.join(' ')} terma termb`);
    expect(terms).toHaveLength(12);
    expect(new Set(terms).size).toBe(12);
    expect(terms[0]).toBe('terma');
  });
});

describe('buildContextSelection (deterministic lexical selection)', () => {
  it('selects the relevant spans in the relevant file and omits unrelated files', () => {
    const { validated } = setup();
    const selection = buildContextSelection({ profile: validated, goal: SHOP_GOAL });

    expect(selection.strategy).toBe('goal-scan');
    expect(selection.indexUsed).toBe(false);
    expect(selection.fallback).toBeNull();
    expect(selection.terms).toEqual(['calculate', 'total', 'rounding', 'price', 'module']);

    // Only price.ts and the weakly matching cart.ts are selected; filler is omitted.
    expect(selection.files.map((file) => file.path)).toEqual(['src/price.ts', 'src/cart.ts']);
    expect(selection.omitted).toEqual([{ path: 'src/other.ts', reason: 'not-relevant' }]);

    const price = selection.files[0];
    expect(price?.selection).toBe('spans');
    expect(price?.fallbackReason).toBeUndefined();
    expect(price?.chunks.length).toBeGreaterThan(0);
    // The matching region is far smaller than the 77-line file.
    expect(price?.lines).toBe(PRICE_FILE.split('\n').length - 1);
    expect(price ? price.selectedBytes : 0).toBeLessThan((price?.bytes ?? 0) / 2);
    expect(price?.chunks.some((chunk) => chunk.reason === 'goal-match')).toBe(true);
    expect(price?.chunks.every((chunk) => chunk.why.includes('goal terms matched lines'))).toBe(
      true,
    );
    expect(price?.chunks.every((chunk) => chunk.symbolIds.length === 0)).toBe(true);

    // cart.ts matches only the single weak `price` line; context is just that slice.
    const cart = selection.files[1];
    expect(cart?.path).toBe('src/cart.ts');
    expect(cart ? cart.selectedBytes : 0).toBeLessThan((cart?.bytes ?? 0) / 4);

    // Totals are consistent with the selected chunks.
    expect(selection.bytesBefore).toBe(
      [PRICE_FILE, CART_FILE, OTHER_FILE].reduce(
        (sum, content) => sum + Buffer.byteLength(content, 'utf8'),
        0,
      ),
    );
    expect(selection.tokensBefore).toBe(
      [PRICE_FILE, CART_FILE, OTHER_FILE].reduce(
        (sum, content) => sum + estimateTokensAccurate(content),
        0,
      ),
    );
    expect(selection.bytesSelected).toBe(
      selection.files.reduce((sum, file) => sum + file.selectedBytes, 0),
    );
    expect(selection.tokensSelected).toBe(
      selection.files.reduce((sum, file) => sum + file.selectedTokens, 0),
    );
    expect(selection.bytesSelected).toBeLessThan(selection.bytesBefore);
    expect(selection.tokensSelected).toBeLessThan(selection.tokensBefore);
  });

  it('keeps chunks exact: original line endings, slices, hashes, tokens, and bytes', () => {
    const { validated } = setup();
    const crlf = 'export const crlfValue = 1;\r\nexport const other = 2;\r\n';
    const root = validated.root;
    commitFiles(root, { 'src/crlf.ts': crlf }, 'crlf');
    // A second validated profile including the CRLF file.
    const profileWithCrlf = shopProfile({
      files: ['src/price.ts', 'src/crlf.ts'],
      create: [],
    });
    writeProfile(root, profileWithCrlf);
    const loaded = loadWorkProfile({ root, profilePath: DEFAULT_PROFILE_PATH });
    const selection = buildContextSelection({
      profile: loaded,
      goal: 'Fix crlfValue line endings',
      contextLines: 0,
    });
    const crlfFile = selection.files.find((file) => file.path === 'src/crlf.ts');
    expect(crlfFile).toBeDefined();
    expect(crlfFile?.sha256).toBe(sha256Hex(crlf));
    const chunk = crlfFile?.chunks[0];
    expect(chunk?.startLine).toBe(1);
    expect(chunk?.endLine).toBe(1);
    expect(chunk?.content).toBe('export const crlfValue = 1;\r\n');
    expect(chunk?.content).toBe(sliceExactLines(crlf, 1, 1));
    expect(chunk?.sha256).toBe(sha256Hex(crlf));
    expect(chunk?.bytes).toBe(Buffer.byteLength(chunk?.content ?? '', 'utf8'));
    expect(chunk?.tokens).toBe(estimateTokensAccurate(chunk?.content ?? ''));

    const price = selection.files.find((file) => file.path === 'src/price.ts');
    for (const priceChunk of price?.chunks ?? []) {
      expect(priceChunk.content).toBe(
        sliceExactLines(PRICE_FILE, priceChunk.startLine, priceChunk.endLine),
      );
    }
  });

  it('is deterministic across repeated calls and canonical JSON serialization', () => {
    const { validated } = setup();
    const first = buildContextSelection({ profile: validated, goal: SHOP_GOAL });
    const second = buildContextSelection({ profile: validated, goal: SHOP_GOAL });
    expect(canonicalJson(first)).toBe(canonicalJson(second));
    expect(first.goalHash).toBe(sha256Hex(SHOP_GOAL));
    expect(first.goal).toBe(SHOP_GOAL);
  });

  it('respects maxFiles by dropping lower-ranked candidates with reason max-files', () => {
    const { validated } = setup();
    const selection = buildContextSelection({
      profile: validated,
      goal: SHOP_GOAL,
      maxFiles: 1,
    });
    expect(selection.files.map((file) => file.path)).toEqual(['src/price.ts']);
    expect(selection.omitted).toEqual([
      { path: 'src/cart.ts', reason: 'max-files' },
      { path: 'src/other.ts', reason: 'not-relevant' },
    ]);
  });

  it('includes context lines only as far as contextLines allows and clamps at file bounds', () => {
    const { validated } = setup();
    const zero = buildContextSelection({ profile: validated, goal: SHOP_GOAL, contextLines: 0 });
    const cart = zero.files.find((file) => file.path === 'src/cart.ts');
    // cart.ts matches `total` on its first comment and `price` on its last
    // comment; with contextLines 0 each chunk is exactly the matched line.
    expect(cart?.chunks.length).toBeGreaterThanOrEqual(1);
    expect(cart?.chunks.every((chunk) => chunk.startLine === chunk.endLine)).toBe(true);
    expect(
      cart?.chunks.every(
        (chunk) => chunk.content === sliceExactLines(CART_FILE, chunk.startLine, chunk.endLine),
      ),
    ).toBe(true);

    const wide = buildContextSelection({
      profile: validated,
      goal: SHOP_GOAL,
      contextLines: 500,
    });
    const price = wide.files.find((file) => file.path === 'src/price.ts');
    expect(price?.chunks.every((chunk) => chunk.startLine >= 1)).toBe(true);
    expect(price?.chunks.every((chunk) => chunk.endLine <= (price?.lines ?? 0))).toBe(true);
  });

  it('falls back to whole files explicitly when no goal term matches anything', () => {
    const { validated } = setup();
    const selection = buildContextSelection({
      profile: validated,
      goal: 'zzzqqq unknownword',
    });
    expect(selection.strategy).toBe('whole-file-fallback');
    expect(selection.indexUsed).toBe(false);
    expect(selection.fallback).toEqual({ mode: 'whole-file', reason: 'no-relevant-spans' });
    expect(selection.files.map((file) => file.path)).toEqual([
      'src/cart.ts',
      'src/other.ts',
      'src/price.ts',
    ]);
    expect(selection.files.every((file) => file.selection === 'whole-file')).toBe(true);
    expect(selection.files.every((file) => file.fallbackReason === 'no-relevant-spans')).toBe(true);
    expect(selection.files.map((file) => file.chunks[0]?.reason)).toEqual([
      'whole-file',
      'whole-file',
      'whole-file',
    ]);
    // Whole profile is included, so omitted contains no loaded file twice.
    expect(selection.omitted).toEqual([]);
    expect(selection.bytesSelected).toBe(selection.bytesBefore);
    expect(selection.tokensSelected).toBe(selection.tokensBefore);
  });

  it('falls back to whole files when confidence is below minScore', () => {
    const { validated } = setup();
    const selection = buildContextSelection({
      profile: validated,
      goal: SHOP_GOAL,
      minScore: 10_000,
    });
    expect(selection.strategy).toBe('whole-file-fallback');
    expect(selection.fallback).toEqual({ mode: 'whole-file', reason: 'low-confidence' });
    expect(selection.files).toHaveLength(3);
    expect(selection.bytesSelected).toBe(selection.bytesBefore);
    expect(selection.omitted).toEqual([]);
  });

  it('never bypasses maxSelectedBytes when the whole-file fallback would exceed the cap', () => {
    const { validated } = setup();
    const selection = buildContextSelection({
      profile: validated,
      goal: 'zzzqqq unknownword',
      maxSelectedBytes: 1,
    });
    expect(selection.strategy).toBe('empty');
    expect(selection.fallback).toEqual({ mode: 'empty', reason: 'budget' });
    expect(selection.files).toEqual([]);
    expect(selection.bytesSelected).toBe(0);
    expect(selection.omitted).toEqual([
      { path: 'src/cart.ts', reason: 'budget' },
      { path: 'src/other.ts', reason: 'budget' },
      { path: 'src/price.ts', reason: 'budget' },
    ]);
  });

  it('returns an empty budget fallback when the whole-file total exceeds maxSelectedBytes', () => {
    const { validated } = setup();
    // Exactly the total source bytes: everything whole would fit.
    const fits = buildContextSelection({
      profile: validated,
      goal: 'zzzqqq unknownword',
      maxSelectedBytes: selectionBytesFor(),
    });
    expect(fits.strategy).toBe('whole-file-fallback');
    expect(fits.files).toHaveLength(3);

    // One byte short: the cap is never bypassed.
    const capped = buildContextSelection({
      profile: validated,
      goal: SHOP_GOAL,
      minScore: 10_000,
      maxSelectedBytes: selectionBytesFor() - 1,
    });
    expect(capped.strategy).toBe('empty');
    expect(capped.fallback).toEqual({ mode: 'empty', reason: 'budget' });
    expect(capped.files).toEqual([]);
    expect(capped.omitted).toEqual([
      { path: 'src/cart.ts', reason: 'budget' },
      { path: 'src/other.ts', reason: 'budget' },
      { path: 'src/price.ts', reason: 'budget' },
    ]);
  });

  it('respects maxFiles in whole-file fallback and omits the rest as max-files', () => {
    const { validated } = setup();
    const selection = buildContextSelection({
      profile: validated,
      goal: 'zzzqqq unknownword',
      maxFiles: 1,
    });
    expect(selection.strategy).toBe('whole-file-fallback');
    expect(selection.fallback).toEqual({ mode: 'whole-file', reason: 'no-relevant-spans' });
    expect(selection.files.map((file) => file.path)).toEqual(['src/cart.ts']);
    expect(selection.omitted).toEqual([
      { path: 'src/other.ts', reason: 'max-files' },
      { path: 'src/price.ts', reason: 'max-files' },
    ]);
    expect(selection.bytesSelected).toBeLessThan(selection.bytesBefore);
  });

  it('returns an explicit empty selection when the byte budget accepts nothing', () => {
    const { validated } = setup();
    const selection = buildContextSelection({
      profile: validated,
      goal: SHOP_GOAL,
      maxSelectedBytes: 1,
    });
    expect(selection.strategy).toBe('empty');
    expect(selection.fallback).toEqual({ mode: 'empty', reason: 'budget' });
    expect(selection.files).toEqual([]);
    expect(selection.bytesSelected).toBe(0);
    expect(selection.tokensSelected).toBe(0);
    // Candidates are accounted for as budget-omitted; unrelated files stay not-relevant.
    expect(selection.omitted).toEqual([
      { path: 'src/cart.ts', reason: 'budget' },
      { path: 'src/other.ts', reason: 'not-relevant' },
      { path: 'src/price.ts', reason: 'budget' },
    ]);
  });

  it('reports missing, empty, and unsafe (symlinked) profile files as omitted', () => {
    const { root, validated } = setup(shopProfile(), { 'src/empty.ts': '' });
    fs.rmSync(path.join(root, 'src/other.ts'));
    const outside = createRepo({ 'secret.ts': 'calculateTotal price rounding secret\n' });
    cleanups.push(outside);
    fs.rmSync(path.join(root, 'src/cart.ts'));
    symlink(root, 'src/cart.ts', path.join(outside, 'secret.ts'), 'file');
    fs.rmSync(path.join(root, 'src/price.ts'));

    const selection = buildContextSelection({ profile: validated, goal: SHOP_GOAL });
    expect(selection.files).toEqual([]);
    expect(selection.strategy).toBe('empty');
    expect(selection.fallback).toEqual({ mode: 'empty', reason: 'missing-files' });
    expect(selection.omitted).toEqual([
      { path: 'src/cart.ts', reason: 'unsafe' },
      { path: 'src/other.ts', reason: 'missing' },
      { path: 'src/price.ts', reason: 'missing' },
    ]);
    expect(JSON.stringify(selection)).not.toContain('secret');
  });

  it('omits an empty tracked file with reason empty while still selecting others', () => {
    const { validated } = setup(shopProfile({ files: ['src/price.ts', 'src/empty.ts'] }), {
      'src/empty.ts': '',
    });
    const selection = buildContextSelection({ profile: validated, goal: SHOP_GOAL });
    expect(selection.files.map((file) => file.path)).toEqual(['src/price.ts']);
    expect(selection.omitted).toEqual([{ path: 'src/empty.ts', reason: 'empty' }]);
    expect(selection.bytesBefore).toBe(Buffer.byteLength(PRICE_FILE, 'utf8'));
  });
});

describe('buildContextSelection (index-assisted)', () => {
  it('uses FTS symbol hits within the profile allowlist and ignores outside files', () => {
    const { validated } = setup();
    const store = createTestStore();
    const allowedFile = store.insertFile('./src/price.ts', 'typescript', 'h', PRICE_FILE.length);
    const symbolId = store.insertSymbol(allowedFile, {
      symbolId: 'src/price.ts::rounding#function',
      name: 'rounding',
      kind: 'function',
      fqn: 'rounding',
      byteStart: 0,
      byteEnd: 10,
      lineStart: 40,
      lineEnd: 42,
    });
    const outsideFile = store.insertFile('src/secret.ts', 'typescript', 'h2', 10);
    store.insertSymbol(outsideFile, {
      symbolId: 'src/secret.ts::rounding#function',
      name: 'rounding',
      kind: 'function',
      fqn: 'rounding',
      byteStart: 0,
      byteEnd: 10,
      lineStart: 1,
      lineEnd: 3,
    });
    store.db.exec("INSERT INTO symbols_fts(symbols_fts) VALUES ('rebuild')");

    const selection = buildContextSelection({
      profile: validated,
      goal: 'Fix rounding',
      store,
      contextLines: 2,
    });
    expect(selection.strategy).toBe('index+goal');
    expect(selection.indexUsed).toBe(true);
    expect(selection.terms).toEqual(['rounding']);
    expect(selection.files[0]?.path).toBe('src/price.ts');
    expect(selection.files[0]?.chunks[0]).toMatchObject({
      startLine: 38,
      endLine: 44,
      reason: 'index-symbol',
      symbolIds: ['src/price.ts::rounding#function'],
    });
    expect(selection.files[0]?.chunks[0]?.why).toBe('symbol rounding matched goal terms: rounding');
    // The symbol in src/secret.ts is outside the profile allowlist.
    expect(selection.files.some((file) => file.path === 'src/secret.ts')).toBe(false);
    expect(selection.omitted).toEqual([
      { path: 'src/cart.ts', reason: 'not-relevant' },
      { path: 'src/other.ts', reason: 'not-relevant' },
    ]);
    expect(symbolId).toBeGreaterThan(0);
  });

  it('falls back to the deterministic lexical scan when the index cannot be queried', () => {
    const { validated } = setup();
    const baseline = buildContextSelection({ profile: validated, goal: SHOP_GOAL });
    const brokenStore = createTestStore();
    brokenStore.db.close();

    const fallback = buildContextSelection({
      profile: validated,
      goal: SHOP_GOAL,
      store: brokenStore,
    });
    expect(fallback.strategy).toBe('goal-scan');
    expect(fallback.indexUsed).toBe(false);
    expect(canonicalJson(projection(fallback))).toBe(canonicalJson(projection(baseline)));
  });

  it('falls back to lexical scan when the index has no symbol hits in scope', () => {
    const { validated } = setup();
    const store = createTestStore();
    const fileId = store.insertFile('src/elsewhere.ts', 'typescript', 'h', 10);
    store.insertSymbol(fileId, {
      symbolId: 'src/elsewhere.ts::rounding#function',
      name: 'rounding',
      kind: 'function',
      fqn: 'rounding',
      byteStart: 0,
      byteEnd: 10,
      lineStart: 1,
      lineEnd: 2,
    });
    store.db.exec("INSERT INTO symbols_fts(symbols_fts) VALUES ('rebuild')");

    const selection = buildContextSelection({
      profile: validated,
      goal: 'Fix rounding',
      store,
    });
    expect(selection.strategy).toBe('goal-scan');
    expect(selection.indexUsed).toBe(false);
    expect(selection.files.length).toBeGreaterThan(0);
  });
});

describe('buildWholeProfileSelection', () => {
  it('baselines every loaded profile file whole, sorted by path, with exact contents', () => {
    const { validated } = setup();
    const selection = buildWholeProfileSelection(validated, SHOP_GOAL);
    expect(selection.strategy).toBe('whole-profile');
    expect(selection.indexUsed).toBe(false);
    expect(selection.fallback).toBeNull();
    expect(selection.terms).toEqual(['calculate', 'total', 'rounding', 'price', 'module']);
    expect(selection.files.map((file) => file.path)).toEqual([
      'src/cart.ts',
      'src/other.ts',
      'src/price.ts',
    ]);
    for (const file of selection.files) {
      expect(file.selection).toBe('whole-file');
      expect(file.fallbackReason).toBeUndefined();
      expect(file.chunks).toHaveLength(1);
      expect(file.chunks[0]?.startLine).toBe(1);
      expect(file.chunks[0]?.endLine).toBe(file.lines);
      expect(file.chunks[0]?.content).toBe(
        { 'src/cart.ts': CART_FILE, 'src/other.ts': OTHER_FILE, 'src/price.ts': PRICE_FILE }[
          file.path
        ],
      );
      expect(file.chunks[0]?.content).toBe(
        sliceExactLines(file.chunks[0]?.content ?? '', 1, file.lines),
      );
      expect(file.selectedBytes).toBe(file.bytes);
    }
    expect(selection.bytesSelected).toBe(selection.bytesBefore);
    expect(selection.tokensSelected).toBe(selection.tokensBefore);
    expect(selection.omitted).toEqual([]);
  });

  it('is deterministic', () => {
    const { validated } = setup();
    expect(canonicalJson(buildWholeProfileSelection(validated, SHOP_GOAL))).toBe(
      canonicalJson(buildWholeProfileSelection(validated, SHOP_GOAL)),
    );
  });
});
