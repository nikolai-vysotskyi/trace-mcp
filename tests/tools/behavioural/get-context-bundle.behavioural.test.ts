/**
 * Behavioural coverage for `getContextBundle()`. Builds primary symbol + shared
 * import dependency + a caller fixture so we can verify output shape
 * ({ primary, dependencies, callers, totalTokens, truncated }), batch shared-
 * import deduplication, includeCallers, tokenBudget, and outputFormat='markdown'.
 */

import { afterEach, beforeEach, describe, expect, it } from 'vitest';
import { Store } from '../../../src/db/store.js';
import { getContextBundle } from '../../../src/tools/navigation/context-bundle.js';
import { createTestStore, createTmpFixture, removeTmpDir } from '../../test-utils.js';

interface Fixture {
  store: Store;
  rootPath: string;
  primaryAId: string;
  primaryBId: string;
  sharedDepId: string;
}

const SHARED_SRC = 'export function shared() { return 1; }\n';
const A_SRC = 'export function consumerA() { return shared(); }\n';
const B_SRC = 'export function consumerB() { return shared(); }\n';
const CALLER_SRC = 'import { consumerA } from "./a"; export function caller() { consumerA(); }\n';

function seed(): Fixture {
  const rootPath = createTmpFixture({
    'src/shared.ts': SHARED_SRC,
    'src/a.ts': A_SRC,
    'src/b.ts': B_SRC,
    'src/caller.ts': CALLER_SRC,
  });

  const store = createTestStore();

  const sharedFile = store.insertFile('src/shared.ts', 'typescript', 'h-shared', SHARED_SRC.length);
  const sharedSymInternalId = store.insertSymbol(sharedFile, {
    symbolId: 'src/shared.ts::shared#function',
    name: 'shared',
    kind: 'function',
    fqn: 'shared',
    byteStart: 0,
    byteEnd: SHARED_SRC.length,
    lineStart: 1,
    lineEnd: 1,
    signature: 'function shared()',
  });
  const sharedNid = store.getNodeId('symbol', sharedSymInternalId)!;

  const aFile = store.insertFile('src/a.ts', 'typescript', 'h-a', A_SRC.length);
  const aSym = store.insertSymbol(aFile, {
    symbolId: 'src/a.ts::consumerA#function',
    name: 'consumerA',
    kind: 'function',
    fqn: 'consumerA',
    byteStart: 0,
    byteEnd: A_SRC.length,
    lineStart: 1,
    lineEnd: 1,
    signature: 'function consumerA()',
  });
  const aNid = store.getNodeId('symbol', aSym)!;

  const bFile = store.insertFile('src/b.ts', 'typescript', 'h-b', B_SRC.length);
  const bSym = store.insertSymbol(bFile, {
    symbolId: 'src/b.ts::consumerB#function',
    name: 'consumerB',
    kind: 'function',
    fqn: 'consumerB',
    byteStart: 0,
    byteEnd: B_SRC.length,
    lineStart: 1,
    lineEnd: 1,
    signature: 'function consumerB()',
  });
  const bNid = store.getNodeId('symbol', bSym)!;

  // Both consumers import the same shared symbol (deduplication target).
  store.insertEdge(aNid, sharedNid, 'esm_imports', true, undefined, false, 'ast_resolved');
  store.insertEdge(bNid, sharedNid, 'esm_imports', true, undefined, false, 'ast_resolved');

  // Add a caller of consumerA so includeCallers has something to surface.
  const callerFile = store.insertFile('src/caller.ts', 'typescript', 'h-caller', CALLER_SRC.length);
  const callerSym = store.insertSymbol(callerFile, {
    symbolId: 'src/caller.ts::caller#function',
    name: 'caller',
    kind: 'function',
    fqn: 'caller',
    byteStart: 0,
    byteEnd: CALLER_SRC.length,
    lineStart: 1,
    lineEnd: 1,
    signature: 'function caller()',
  });
  const callerNid = store.getNodeId('symbol', callerSym)!;
  store.insertEdge(callerNid, aNid, 'calls', true, undefined, false, 'ast_resolved');

  return {
    store,
    rootPath,
    primaryAId: 'src/a.ts::consumerA#function',
    primaryBId: 'src/b.ts::consumerB#function',
    sharedDepId: 'src/shared.ts::shared#function',
  };
}

describe('getContextBundle() — behavioural contract', () => {
  let ctx: Fixture;

  beforeEach(() => {
    ctx = seed();
  });

  afterEach(() => {
    removeTmpDir(ctx.rootPath);
  });

  it('single symbol returns shape { primary, dependencies, callers, totalTokens, truncated }', () => {
    const result = getContextBundle(ctx.store, ctx.rootPath, {
      symbolIds: [ctx.primaryAId],
    });
    expect(result.isOk()).toBe(true);
    const bundle = result._unsafeUnwrap();
    expect(Array.isArray(bundle.primary)).toBe(true);
    expect(Array.isArray(bundle.dependencies)).toBe(true);
    expect(Array.isArray(bundle.callers)).toBe(true);
    expect(typeof bundle.totalTokens).toBe('number');
    expect(typeof bundle.truncated).toBe('boolean');
    expect(bundle.primary.map((p) => p.symbol_id)).toContain(ctx.primaryAId);
  });

  it('batch symbol_ids deduplicates shared imports', () => {
    const result = getContextBundle(ctx.store, ctx.rootPath, {
      symbolIds: [ctx.primaryAId, ctx.primaryBId],
    });
    expect(result.isOk()).toBe(true);
    const bundle = result._unsafeUnwrap();
    // shared appears as a dep only once even though both consumers import it
    const sharedHits = bundle.dependencies.filter((d) => d.symbol_id === ctx.sharedDepId);
    expect(sharedHits.length).toBe(1);
    expect(bundle.primary.length).toBe(2);
  });

  it('includeCallers=true surfaces incoming-call references', () => {
    const result = getContextBundle(ctx.store, ctx.rootPath, {
      symbolIds: [ctx.primaryAId],
      includeCallers: true,
    });
    expect(result.isOk()).toBe(true);
    const bundle = result._unsafeUnwrap();
    const callerNames = bundle.callers.map((c) => c.name);
    expect(callerNames).toContain('caller');
  });

  it('includeCallers default (false) returns empty callers list', () => {
    const result = getContextBundle(ctx.store, ctx.rootPath, {
      symbolIds: [ctx.primaryAId],
    });
    expect(result.isOk()).toBe(true);
    expect(result._unsafeUnwrap().callers).toEqual([]);
  });

  it('respects tokenBudget — totalTokens stays within budget', () => {
    const result = getContextBundle(ctx.store, ctx.rootPath, {
      symbolIds: [ctx.primaryAId, ctx.primaryBId],
      tokenBudget: 100,
    });
    expect(result.isOk()).toBe(true);
    expect(result._unsafeUnwrap().totalTokens).toBeLessThanOrEqual(100);
  });

  /**
   * TRA-1090: the markdown bundle carried only signatures for three months —
   * `FileReadCache` used a bare `require('node:fs')`, which throws under ESM
   * and was swallowed by a catch. Nothing asserted that a body ever reached
   * the caller, so the PR-context benchmark measured a source-free context and
   * reported it as 90.6% savings. Assert on the body, not on the shape.
   */
  it('markdown output carries the primary symbol body, not just its signature', () => {
    const result = getContextBundle(ctx.store, ctx.rootPath, {
      symbolIds: [ctx.primaryAId],
      outputFormat: 'markdown',
      tokenBudget: 8000,
    });
    expect(result.isOk()).toBe(true);
    const content = result._unsafeUnwrap().content ?? '';
    expect(content).toContain('return shared();');
  });

  it.each(['é à ê', 'Привет', '漢字かな', '😀🚀'])(
    'preserves source after %s in a bundle',
    (prefix) => {
      const body = 'function café() { return "exact"; }';
      const content = `// ${prefix}\n${body}\n`;
      const rootPath = createTmpFixture({ 'src/unicode.ts': content });
      const store = createTestStore();
      try {
        const fileId = store.insertFile(
          'src/unicode.ts',
          'typescript',
          'h-unicode',
          Buffer.byteLength(content),
        );
        const start = content.indexOf(body);
        const symbolId = 'src/unicode.ts::café#function';
        store.insertSymbol(fileId, {
          symbolId,
          name: 'café',
          kind: 'function',
          fqn: 'café',
          byteStart: start,
          byteEnd: start + body.length,
          lineStart: 2,
          lineEnd: 2,
          signature: 'function café()',
        });
        const result = getContextBundle(store, rootPath, {
          symbolIds: [symbolId],
          outputFormat: 'markdown',
          tokenBudget: 8000,
        });
        expect(result.isOk()).toBe(true);
        expect(result._unsafeUnwrap().content).toContain(body);
      } finally {
        removeTmpDir(rootPath);
      }
    },
  );

  it('unknown symbol_id returns err with NOT_FOUND', () => {
    const result = getContextBundle(ctx.store, ctx.rootPath, {
      symbolIds: ['src/does-not-exist.ts::nope#function'],
    });
    expect(result.isErr()).toBe(true);
  });

  /**
   * TRA-1100 code review: a dependency assembly drops entirely (no source,
   * no signature — `tryAssemble` returns null) must not appear in the
   * returned `dependencies` array, and must not shift a later, valid
   * dependency out of the list. A count-based slice of the pre-assembly
   * list gets this wrong: it keeps the first N *requested* deps regardless
   * of which ones assembly actually kept, so metadata can list a dropped
   * symbol and omit a rendered one.
   */
  it('a dependency assembly drops entirely is excluded, without displacing a later one', () => {
    const primarySrc = `import { depBefore } from "./before";\nimport { depGhost } from "./ghost";\nimport { depAfter } from "./after";\nexport function primary() { return depBefore() + depAfter(); }\n`;
    const beforeSrc = 'export function depBefore() { return 1; }\n';
    const afterSrc = 'export function depAfter() { return 2; }\n';
    const rootPath = createTmpFixture({
      'src/primary.ts': primarySrc,
      'src/before.ts': beforeSrc,
      'src/after.ts': afterSrc,
      // 'src/ghost.ts' deliberately not written — its symbol has no readable
      // source, and (below) no signature either, so it can't be assembled.
    });
    const store = createTestStore();

    const primaryFile = store.insertFile('src/primary.ts', 'typescript', 'h-p', primarySrc.length);
    const primaryInternalId = store.insertSymbol(primaryFile, {
      symbolId: 'src/primary.ts::primary#function',
      name: 'primary',
      kind: 'function',
      fqn: 'primary',
      byteStart: 0,
      byteEnd: primarySrc.length,
      lineStart: 1,
      lineEnd: 1,
      signature: 'function primary()',
    });
    const primaryNid = store.getNodeId('symbol', primaryInternalId)!;

    const beforeFile = store.insertFile('src/before.ts', 'typescript', 'h-b', beforeSrc.length);
    const beforeInternalId = store.insertSymbol(beforeFile, {
      symbolId: 'src/before.ts::depBefore#function',
      name: 'depBefore',
      kind: 'function',
      fqn: 'depBefore',
      byteStart: 0,
      byteEnd: beforeSrc.length,
      lineStart: 1,
      lineEnd: 1,
      signature: 'function depBefore()',
    });
    const beforeNid = store.getNodeId('symbol', beforeInternalId)!;

    // No file written on disk for 'src/ghost.ts' and no `signature` given —
    // tryAssemble has neither source nor signature to fall back to.
    const ghostFile = store.insertFile('src/ghost.ts', 'typescript', 'h-g', 0);
    const ghostInternalId = store.insertSymbol(ghostFile, {
      symbolId: 'src/ghost.ts::depGhost#function',
      name: 'depGhost',
      kind: 'function',
      fqn: 'depGhost',
      byteStart: 0,
      byteEnd: 0,
      lineStart: 1,
      lineEnd: 1,
    });
    const ghostNid = store.getNodeId('symbol', ghostInternalId)!;

    const afterFile = store.insertFile('src/after.ts', 'typescript', 'h-a', afterSrc.length);
    const afterInternalId = store.insertSymbol(afterFile, {
      symbolId: 'src/after.ts::depAfter#function',
      name: 'depAfter',
      kind: 'function',
      fqn: 'depAfter',
      byteStart: 0,
      byteEnd: afterSrc.length,
      lineStart: 1,
      lineEnd: 1,
      signature: 'function depAfter()',
    });
    const afterNid = store.getNodeId('symbol', afterInternalId)!;

    store.insertEdge(primaryNid, beforeNid, 'esm_imports', true, undefined, false, 'ast_resolved');
    store.insertEdge(primaryNid, ghostNid, 'esm_imports', true, undefined, false, 'ast_resolved');
    store.insertEdge(primaryNid, afterNid, 'esm_imports', true, undefined, false, 'ast_resolved');

    try {
      const result = getContextBundle(store, rootPath, {
        symbolIds: ['src/primary.ts::primary#function'],
        outputFormat: 'markdown',
        tokenBudget: 8000,
      });
      expect(result.isOk()).toBe(true);
      const bundle = result._unsafeUnwrap();

      const depIds = bundle.dependencies.map((d) => d.symbol_id);
      expect(depIds).not.toContain('src/ghost.ts::depGhost#function');
      expect(depIds).toContain('src/before.ts::depBefore#function');
      expect(depIds).toContain('src/after.ts::depAfter#function');
      expect(bundle.dependencies.every((d) => d.detail === 'full')).toBe(true);

      const content = bundle.content ?? '';
      expect(content).toContain('return 1;');
      expect(content).toContain('return 2;');
    } finally {
      removeTmpDir(rootPath);
    }
  });
});

/**
 * TRA-1141: `__module__:foo` spans the whole file, so asking for it together
 * with a function inside it — which is what a changed-symbol review bundle does
 * on every commit that touches top-level code — shipped that function's body
 * twice. Measured on the PR-context benchmark's 13 losing PRs: 49 770 → 40 991
 * tokens across the set, worst case −136% → −52% against reading the files.
 */
describe('getContextBundle() — a container and its member ship one copy', () => {
  const MOD_SRC = [
    "const banner = 'top-level';",
    'export function inner() {',
    "  return 'INNER_BODY_MARKER';",
    '}',
    '',
  ].join('\n');
  let rootPath: string;
  let store: Store;

  beforeEach(() => {
    rootPath = createTmpFixture({ 'src/mod.ts': MOD_SRC });
    store = createTestStore();
    const fileId = store.insertFile('src/mod.ts', 'typescript', 'h-mod', MOD_SRC.length);
    store.insertSymbol(fileId, {
      symbolId: 'src/mod.ts::__module__#namespace',
      name: '__module__:mod',
      kind: 'namespace',
      fqn: '__module__:mod',
      byteStart: 0,
      byteEnd: MOD_SRC.length,
      lineStart: 1,
      lineEnd: 5,
      signature: '(module body) src/mod.ts',
    });
    store.insertSymbol(fileId, {
      symbolId: 'src/mod.ts::inner#function',
      name: 'inner',
      kind: 'function',
      fqn: 'inner',
      byteStart: MOD_SRC.indexOf('export function inner'),
      byteEnd: MOD_SRC.lastIndexOf('}') + 1,
      lineStart: 2,
      lineEnd: 4,
      signature: 'function inner()',
    });
  });

  afterEach(() => {
    removeTmpDir(rootPath);
  });

  it('emits the member body once, and still reports both symbols as delivered', () => {
    const result = getContextBundle(store, rootPath, {
      symbolIds: ['src/mod.ts::__module__#namespace', 'src/mod.ts::inner#function'],
      outputFormat: 'markdown',
      tokenBudget: 8000,
    });
    expect(result.isOk()).toBe(true);
    const bundle = result._unsafeUnwrap();
    const content = bundle.content ?? '';
    expect(content).toContain('INNER_BODY_MARKER');
    expect(content.split('INNER_BODY_MARKER').length - 1).toBe(1);
    // Both stay in the reported list: the member's bytes are inside the
    // container that replaced it, so it inherits that container's `detail`.
    expect(bundle.primary.map((p) => p.symbol_id).sort()).toEqual([
      'src/mod.ts::__module__#namespace',
      'src/mod.ts::inner#function',
    ]);
    expect(bundle.primary.every((p) => p.detail === 'full')).toBe(true);
  });
});

describe('getContextBundle() — a wrapper far larger than its changed symbols yields to them', () => {
  const FILLER = `// module filler line\n`.repeat(400);
  const SRC = [
    "const TOP_LEVEL_ONLY = 'TOP_LEVEL_MARKER';",
    FILLER,
    'export function changed() {',
    "  return 'CHANGED_BODY_MARKER';",
    '}',
    '',
  ].join('\n');
  let rootPath: string;
  let store: Store;

  beforeEach(() => {
    rootPath = createTmpFixture({ 'src/large.ts': SRC });
    store = createTestStore();
    const fileId = store.insertFile('src/large.ts', 'typescript', 'h-large', SRC.length);
    store.insertSymbol(fileId, {
      symbolId: 'src/large.ts::__module__#namespace',
      name: '__module__:large',
      kind: 'namespace',
      fqn: '__module__:large',
      byteStart: 0,
      byteEnd: SRC.length,
      lineStart: 1,
      lineEnd: SRC.split('\n').length,
      signature: '(module body) src/large.ts',
      metadata: JSON.stringify({ synthetic: true }),
    });
    store.insertSymbol(fileId, {
      symbolId: 'src/large.ts::changed#function',
      name: 'changed',
      kind: 'function',
      fqn: 'changed',
      byteStart: SRC.indexOf('export function changed'),
      byteEnd: SRC.lastIndexOf('}') + 1,
      lineStart: SRC.slice(0, SRC.indexOf('export function changed')).split('\n').length,
      lineEnd: SRC.split('\n').length - 1,
      signature: 'function changed()',
    });
  });

  afterEach(() => {
    removeTmpDir(rootPath);
  });

  it('ships the changed member body, not the whole file, and explains the elided wrapper', () => {
    const result = getContextBundle(store, rootPath, {
      symbolIds: ['src/large.ts::__module__#namespace', 'src/large.ts::changed#function'],
      outputFormat: 'markdown',
      tokenBudget: 8000,
    });
    expect(result.isOk()).toBe(true);
    const bundle = result._unsafeUnwrap();
    expect(bundle.content ?? '').toContain('CHANGED_BODY_MARKER');
    expect(bundle.content ?? '').not.toContain('TOP_LEVEL_MARKER');
    expect(
      bundle.primary.find((p) => p.symbol_id === 'src/large.ts::changed#function')?.detail,
    ).toBe('full');
    expect(
      bundle.primary.find((p) => p.symbol_id === 'src/large.ts::__module__#namespace')?.detail,
    ).not.toBe('full');
    expect(bundle.coverage.primary.omitted).toEqual(
      expect.arrayContaining([
        expect.objectContaining({
          symbol_id: 'src/large.ts::__module__#namespace',
          reason: 'container_elided',
        }),
      ]),
    );
  });

  it('also demotes a large wrapper when it is the only requested symbol in the file', () => {
    const result = getContextBundle(store, rootPath, {
      symbolIds: ['src/large.ts::__module__#namespace'],
      outputFormat: 'markdown',
      tokenBudget: 8000,
    });
    expect(result.isOk()).toBe(true);
    const bundle = result._unsafeUnwrap();
    expect(bundle.content ?? '').not.toContain('TOP_LEVEL_MARKER');
    expect(bundle.primary[0]?.detail).not.toBe('full');
    expect(bundle.coverage.primary.omitted[0]?.reason).toBe('container_elided');
  });
});

/**
 * Both cases below came out of review of the TRA-1141 change and are the two
 * ways it was still wrong: the reported delivery flag described what the bundle
 * asked the assembler for rather than what came back — TRA-1100 landed `detail`
 * for that in parallel, and these assert it stays true through the containment
 * rules — and containment was only ever checked in one direction.
 */
describe('getContextBundle() — delivery is reported, not requested', () => {
  const BIG = (marker: string) =>
    `export function ${marker}() {\n${`  // ${marker} filler line\n`.repeat(60)}  return '${marker}';\n}\n`;
  const A_SRC = BIG('bigA');
  const B_SRC = BIG('bigB');
  const CONTAINER_SRC = [
    'export class Container {',
    '  method() {',
    "    return 'METHOD_BODY_MARKER';",
    '  }',
    '}',
    '',
  ].join('\n');
  let rootPath: string;
  let store: Store;

  beforeEach(() => {
    rootPath = createTmpFixture({
      'src/a.ts': A_SRC,
      'src/b.ts': B_SRC,
      'src/container.ts': CONTAINER_SRC,
    });
    store = createTestStore();
    for (const [rel, src, name] of [
      ['src/a.ts', A_SRC, 'bigA'],
      ['src/b.ts', B_SRC, 'bigB'],
    ] as const) {
      const fileId = store.insertFile(rel, 'typescript', `h-${name}`, src.length);
      store.insertSymbol(fileId, {
        symbolId: `${rel}::${name}#function`,
        name,
        kind: 'function',
        fqn: name,
        byteStart: 0,
        byteEnd: src.length,
        lineStart: 1,
        lineEnd: src.split('\n').length,
        signature: `function ${name}()`,
      });
    }
    const containerFile = store.insertFile(
      'src/container.ts',
      'typescript',
      'h-container',
      CONTAINER_SRC.length,
    );
    const containerSym = store.insertSymbol(containerFile, {
      symbolId: 'src/container.ts::Container#class',
      name: 'Container',
      kind: 'class',
      fqn: 'Container',
      byteStart: 0,
      byteEnd: CONTAINER_SRC.indexOf('}\n', CONTAINER_SRC.indexOf('  }')) + 1,
      lineStart: 1,
      lineEnd: 5,
      signature: 'class Container',
    });
    const methodSym = store.insertSymbol(containerFile, {
      symbolId: 'src/container.ts::Container.method#method',
      name: 'method',
      kind: 'method',
      fqn: 'Container.method',
      byteStart: CONTAINER_SRC.indexOf('  method()'),
      byteEnd: CONTAINER_SRC.indexOf('  }') + 3,
      lineStart: 2,
      lineEnd: 4,
      signature: 'method()',
    });
    // The class surfaces as an import dependency of its own method — the shape
    // that shipped the method's body twice.
    store.insertEdge(
      store.getNodeId('symbol', methodSym)!,
      store.getNodeId('symbol', containerSym)!,
      'esm_imports',
      true,
      undefined,
      false,
      'ast_resolved',
    );
  });

  afterEach(() => {
    removeTmpDir(rootPath);
  });

  it('reports detail !== full when the budget left room for signatures only', () => {
    const result = getContextBundle(store, rootPath, {
      symbolIds: ['src/a.ts::bigA#function', 'src/b.ts::bigB#function'],
      outputFormat: 'markdown',
      tokenBudget: 60,
    });
    expect(result.isOk()).toBe(true);
    const bundle = result._unsafeUnwrap();
    expect(bundle.content ?? '').not.toContain('filler line');
    expect(bundle.primary.some((p) => p.detail === 'full')).toBe(false);
  });

  it('does not ship a primary twice inside a dependency that contains it', () => {
    const result = getContextBundle(store, rootPath, {
      symbolIds: ['src/container.ts::Container.method#method'],
      outputFormat: 'markdown',
      tokenBudget: 8000,
    });
    expect(result.isOk()).toBe(true);
    const bundle = result._unsafeUnwrap();
    // The containing class is present as a dependency — the guard is that its
    // body is not, because it would repeat the primary.
    expect(bundle.dependencies.map((d) => d.symbol_id)).toContain(
      'src/container.ts::Container#class',
    );
    const content = bundle.content ?? '';
    expect(content).toContain('METHOD_BODY_MARKER');
    expect(content.split('METHOD_BODY_MARKER').length - 1).toBe(1);
  });
});

/**
 * Three levels of nesting, all requested together, with the outermost too large
 * to ship. Found in review: restoring a whole chain at once put a member back
 * beside an ancestor that then shipped in full, which is the duplication this
 * change removes.
 */
describe('getContextBundle() — restoring a dropped member does not re-duplicate', () => {
  const FILLER = `    // padding line\n`.repeat(400);
  const SRC = [
    'export class Container {',
    '  method() {',
    '    function inner() {',
    "      return 'INNER_MARKER';",
    '    }',
    '    return inner();',
    '  }',
    '  filler() {',
    FILLER.trimEnd(),
    '  }',
    '}',
    '',
  ].join('\n');
  let rootPath: string;
  let store: Store;

  beforeEach(() => {
    rootPath = createTmpFixture({ 'src/nested.ts': SRC });
    store = createTestStore();
    const fileId = store.insertFile('src/nested.ts', 'typescript', 'h-nested', SRC.length);
    const add = (id: string, name: string, kind: string, start: number, end: number) =>
      store.insertSymbol(fileId, {
        symbolId: id,
        name,
        kind,
        fqn: name,
        byteStart: start,
        byteEnd: end,
        lineStart: 1,
        lineEnd: 2,
        signature: `${kind} ${name}`,
      });
    add('src/nested.ts::Container#class', 'Container', 'class', 0, SRC.length);
    add(
      'src/nested.ts::Container.method#method',
      'method',
      'method',
      SRC.indexOf('  method()'),
      SRC.indexOf('  filler()'),
    );
    add(
      'src/nested.ts::inner#function',
      'inner',
      'function',
      SRC.indexOf('    function inner()'),
      SRC.indexOf('    return inner();'),
    );
  });

  afterEach(() => {
    removeTmpDir(rootPath);
  });

  it('ships the innermost body once when the outermost container does not fit', () => {
    const result = getContextBundle(store, rootPath, {
      symbolIds: [
        'src/nested.ts::Container#class',
        'src/nested.ts::Container.method#method',
        'src/nested.ts::inner#function',
      ],
      outputFormat: 'markdown',
      tokenBudget: 900,
    });
    expect(result.isOk()).toBe(true);
    const bundle = result._unsafeUnwrap();
    const content = bundle.content ?? '';
    // The class is too large for this budget, so the member below it comes back —
    // but only one copy of the innermost body may appear.
    expect(content).toContain('INNER_MARKER');
    expect(content.split('INNER_MARKER').length - 1).toBe(1);
    // And the innermost symbol reports the detail of whichever ancestor ended up
    // carrying it, not of the outermost one that was reduced to a signature.
    const inner = bundle.primary.find((x) => x.symbol_id === 'src/nested.ts::inner#function');
    expect(inner?.detail).toBe('full');
  });
});

/**
 * TRA-1144: some containers cannot be delivered at any budget — `axios#11119`'s
 * changed symbol is a whole 24,000-token README, and the PR-context benchmark
 * has 42 of 60 PRs where at least one changed body does not fit. What the
 * payload said about that was a signature line, which reads like the whole
 * answer. It now says the body was dropped, and by how much.
 */
describe('getContextBundle() — a body the budget refused is declared, not silently a signature', () => {
  const BIG_SRC = `export function big() {\n${'  // padding padding padding padding padding\n'.repeat(300)}}\n`;
  let rootPath: string;
  let store: Store;

  beforeEach(() => {
    rootPath = createTmpFixture({ 'src/one.ts': BIG_SRC });
    store = createTestStore();
    const fileId = store.insertFile('src/one.ts', 'typescript', 'h-one', BIG_SRC.length);
    store.insertSymbol(fileId, {
      symbolId: 'src/one.ts::big#function',
      name: 'big',
      kind: 'function',
      fqn: 'big',
      byteStart: 0,
      byteEnd: BIG_SRC.length,
      lineStart: 1,
      lineEnd: BIG_SRC.split('\n').length,
      signature: 'function big()',
    });
  });

  afterEach(() => {
    removeTmpDir(rootPath);
  });

  it('names the omitted body and its size next to the signature', () => {
    const result = getContextBundle(store, rootPath, {
      symbolIds: ['src/one.ts::big#function'],
      outputFormat: 'markdown',
      tokenBudget: 500,
    });
    expect(result.isOk()).toBe(true);
    const bundle = result._unsafeUnwrap();
    const content = bundle.content ?? '';

    expect(content).toContain('function big()');
    expect(content).toMatch(/\[body omitted — \d+ tokens, over this section's budget\]/);
    // The declaration is a fact about this response, so it has to agree with
    // what the response actually reports about the symbol.
    expect(bundle.primary[0].detail).not.toBe('full');
    expect(bundle.totalTokens).toBeLessThanOrEqual(500);
  });

  it('says nothing when the body fits and ships whole', () => {
    const fits = getContextBundle(store, rootPath, {
      symbolIds: ['src/one.ts::big#function'],
      outputFormat: 'markdown',
      tokenBudget: 100_000,
    });
    expect(fits._unsafeUnwrap().content ?? '').not.toContain('body omitted');
  });
});

/**
 * The marker must not fire for the entries the bundle caps *before* the
 * assembler runs — dependencies past `MAX_FULL_SOURCE_DEPS`, markdown, whole-file
 * containers. Those reach `no_source` too, and they have no omitted body to
 * report because their source was never read. Raised in review of TRA-1144: the
 * two routes land on the same tier and nothing pinned them apart.
 */
describe('getContextBundle() — priority packing, coverage metadata and options', () => {
  const bigBody = (marker: string, size: number) =>
    `export function ${marker}() {\n  const body = '${marker}_BODY_MARKER';\n  ${'// filler\n'.repeat(size)}\n  return body;\n}\n`;

  function seedPriority(): { store: Store; rootPath: string; primaryA: string; primaryB: string } {
    const A_SRC = bigBody('primaryA', 800);
    const B_SRC = bigBody('primaryB', 800);
    const D1_SRC = bigBody('depOne', 800);
    const D2_SRC = bigBody('depTwo', 800);
    const rootPath = createTmpFixture({
      'src/a.ts': A_SRC,
      'src/b.ts': B_SRC,
      'src/d1.ts': D1_SRC,
      'src/d2.ts': D2_SRC,
    });
    const store = createTestStore();
    const insert = (rel: string, src: string, name: string) => {
      const file = store.insertFile(rel, 'typescript', `h-${name}`, src.length);
      const internal = store.insertSymbol(file, {
        symbolId: `${rel}::${name}#function`,
        name,
        kind: 'function',
        fqn: name,
        byteStart: 0,
        byteEnd: src.length,
        lineStart: 1,
        lineEnd: src.split('\n').length,
        signature: `function ${name}()`,
      });
      return store.getNodeId('symbol', internal)!;
    };
    const a = insert('src/a.ts', A_SRC, 'primaryA');
    const b = insert('src/b.ts', B_SRC, 'primaryB');
    const d1 = insert('src/d1.ts', D1_SRC, 'depOne');
    const d2 = insert('src/d2.ts', D2_SRC, 'depTwo');
    store.insertEdge(a, d1, 'esm_imports', true, undefined, false, 'ast_resolved');
    store.insertEdge(a, d2, 'esm_imports', true, undefined, false, 'ast_resolved');
    store.insertEdge(b, d1, 'esm_imports', true, undefined, false, 'ast_resolved');
    return {
      store,
      rootPath,
      primaryA: 'src/a.ts::primaryA#function',
      primaryB: 'src/b.ts::primaryB#function',
    };
  }

  it('delivers all requested bodies within the same budget where the legacy 40% split truncated one', () => {
    const { store, rootPath, primaryA, primaryB } = seedPriority();
    try {
      // Each primary body is ~2.3k estimated tokens, so the pair (~4.6k) does
      // not fit the legacy primary share (40% of 8,000 = 3,200) but fits the
      // full bundle budget.
      const symbols = getContextBundle(store, rootPath, {
        symbolIds: [primaryA, primaryB],
        tokenBudget: 8000,
      })._unsafeUnwrap();
      expect(symbols.primary.every((p) => p.detail === 'full')).toBe(true);
      expect(symbols.coverage.primary).toMatchObject({
        requested: 2,
        full: 2,
        degraded: 0,
        dropped: 0,
      });
      expect(symbols.coverage.primary.omitted).toEqual([]);
      expect(symbols.totalTokens).toBeLessThanOrEqual(8000);
      // Dependents are lower value and either fit what is left or degrade.
      expect(symbols.dependencies.some((d) => d.detail !== 'full')).toBe(true);

      const balanced = getContextBundle(store, rootPath, {
        symbolIds: [primaryA, primaryB],
        tokenBudget: 8000,
        focus: 'balanced',
      })._unsafeUnwrap();
      expect(balanced.primary.some((p) => p.detail !== 'full')).toBe(true);
    } finally {
      removeTmpDir(rootPath);
    }
  });

  it('reports which requested symbol did not fit, why, and its body size', () => {
    const { store, rootPath, primaryA } = seedPriority();
    try {
      const bundle = getContextBundle(store, rootPath, {
        symbolIds: [primaryA],
        tokenBudget: 200,
      })._unsafeUnwrap();
      expect(bundle.primary[0]?.detail).not.toBe('full');
      expect(bundle.truncated).toBe(true);
      expect(bundle.coverage.primary).toMatchObject({
        requested: 1,
        full: 0,
        degraded: 1,
        dropped: 0,
      });
      expect(bundle.coverage.primary.omitted).toHaveLength(1);
      expect(bundle.coverage.primary.omitted[0]).toMatchObject({
        symbol_id: primaryA,
        reason: 'budget',
      });
      expect(bundle.coverage.primary.omitted[0].body_tokens).toBeGreaterThan(1000);
    } finally {
      removeTmpDir(rootPath);
    }
  });

  it('include_bodies=false returns signatures/metadata and declares why bodies are absent', () => {
    const { store, rootPath, primaryA } = seedPriority();
    try {
      const bundle = getContextBundle(store, rootPath, {
        symbolIds: [primaryA],
        tokenBudget: 8000,
        includeBodies: false,
        outputFormat: 'markdown',
      })._unsafeUnwrap();
      expect(bundle.primary.every((p) => p.detail === 'no_source')).toBe(true);
      expect(bundle.content ?? '').toContain('function primaryA()');
      expect(bundle.content ?? '').not.toContain('primaryA_BODY_MARKER');
      expect(bundle.coverage.primary.omitted[0]?.reason).toBe('include_bodies_disabled');
    } finally {
      removeTmpDir(rootPath);
    }
  });

  it('accepts maxTokens as an alias for tokenBudget and keeps total tokens within it', () => {
    const { store, rootPath, primaryA } = seedPriority();
    try {
      const bundle = getContextBundle(store, rootPath, {
        symbolIds: [primaryA],
        maxTokens: 500,
      })._unsafeUnwrap();
      expect(bundle.totalTokens).toBeLessThanOrEqual(500);
    } finally {
      removeTmpDir(rootPath);
    }
  });
});

describe('getContextBundle() — no marker for an entry whose source was never read', () => {
  const DEP_SRC = 'export function depN() { return 1; }\n';
  const MAIN_SRC = 'export function main() { return 0; }\n';
  let rootPath: string;
  let store: Store;

  beforeEach(() => {
    const files: Record<string, string> = { 'src/main.ts': MAIN_SRC };
    for (let i = 0; i < 12; i++) files[`src/dep${i}.ts`] = DEP_SRC;
    rootPath = createTmpFixture(files);
    store = createTestStore();

    const mainFile = store.insertFile('src/main.ts', 'typescript', 'h-main', MAIN_SRC.length);
    const mainSym = store.insertSymbol(mainFile, {
      symbolId: 'src/main.ts::main#function',
      name: 'main',
      kind: 'function',
      fqn: 'main',
      byteStart: 0,
      byteEnd: MAIN_SRC.length,
      lineStart: 1,
      lineEnd: 1,
      signature: 'function main()',
    });
    const mainNid = store.getNodeId('symbol', mainSym)!;

    for (let i = 0; i < 12; i++) {
      const f = store.insertFile(`src/dep${i}.ts`, 'typescript', `h-dep${i}`, DEP_SRC.length);
      const s = store.insertSymbol(f, {
        symbolId: `src/dep${i}.ts::dep${i}#function`,
        name: `dep${i}`,
        kind: 'function',
        fqn: `dep${i}`,
        byteStart: 0,
        byteEnd: DEP_SRC.length,
        lineStart: 1,
        lineEnd: 1,
        signature: `function dep${i}()`,
      });
      store.insertEdge(
        mainNid,
        store.getNodeId('symbol', s)!,
        'esm_imports',
        true,
        undefined,
        false,
        'ast_resolved',
      );
    }
  });

  afterEach(() => {
    removeTmpDir(rootPath);
  });

  it('lists the capped dependencies without claiming a body was omitted', () => {
    const result = getContextBundle(store, rootPath, {
      symbolIds: ['src/main.ts::main#function'],
      tokenBudget: 100_000,
      outputFormat: 'markdown',
    });
    expect(result.isOk()).toBe(true);
    const bundle = result._unsafeUnwrap();
    // Past the tenth, dependencies are listed without their source being read.
    expect(bundle.dependencies.some((d) => d.detail === 'no_source')).toBe(true);
    expect(bundle.content ?? '').not.toContain('body omitted');
  });
});
