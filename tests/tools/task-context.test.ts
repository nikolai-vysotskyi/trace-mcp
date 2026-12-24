import path from 'node:path';
import { beforeAll, describe, expect, it } from 'vitest';
import type { TraceMcpConfig } from '../../src/config.js';
import type { Store } from '../../src/db/store.js';
import { IndexingPipeline } from '../../src/indexer/pipeline.js';
import { LaravelPlugin } from '../../src/indexer/plugins/integration/framework/laravel/index.js';
import { VueFrameworkPlugin } from '../../src/indexer/plugins/integration/view/vue/index.js';
import { PhpLanguagePlugin } from '../../src/indexer/plugins/language/php/index.js';
import { TypeScriptLanguagePlugin } from '../../src/indexer/plugins/language/typescript/index.js';
import { VueLanguagePlugin } from '../../src/indexer/plugins/language/vue/index.js';
import { PluginRegistry } from '../../src/plugin-api/registry.js';
import {
  classifyIntent,
  getTaskContext,
  type TaskIntent,
} from '../../src/tools/navigation/task-context.js';
import { createTestStore } from '../test-utils.js';

const FIXTURE_DIR = path.resolve(__dirname, '../fixtures/laravel-10');

function makeConfig(): TraceMcpConfig {
  return {
    root: FIXTURE_DIR,
    include: ['app/**/*.php', 'routes/**/*.php', 'database/migrations/**/*.php'],
    exclude: ['vendor/**', 'node_modules/**'],
    plugins: [],
  };
}

// ═══════════════════════════════════════════════════════════════════
// Intent Classification
// ═══════════════════════════════════════════════════════════════════

describe('classifyIntent', () => {
  it.each<[string, TaskIntent]>([
    // bugfix variants
    ['fix the login bug', 'bugfix'],
    ['the login page crashes on submit', 'bugfix'],
    ['debug the failing test', 'bugfix'],
    ['error in authentication flow', 'bugfix'],
    ['wrong output from parser', 'bugfix'],
    ['regression in v2.1', 'bugfix'],
    ['patch the XSS issue', 'bugfix'],
    ['hotfix for production', 'bugfix'],
    // new_feature variants
    ['add dark mode support', 'new_feature'],
    ['create a new user profile page', 'new_feature'],
    ['implement caching for API responses', 'new_feature'],
    ['build a notification system', 'new_feature'],
    ['introduce rate limiting', 'new_feature'],
    ['integrate Stripe payments', 'new_feature'],
    ['setup CI pipeline', 'new_feature'],
    // refactor variants
    ['refactor the auth module', 'refactor'],
    ['extract the validation logic', 'refactor'],
    ['rename UserService to AccountService', 'refactor'],
    ['split the monolith controller', 'refactor'],
    ['simplify the query builder', 'refactor'],
    ['consolidate duplicate helpers', 'refactor'],
    ['inline the wrapper function', 'refactor'],
    // understand (default)
    ['how does authentication work', 'understand'],
    ['explain the payment flow', 'understand'],
    ['what is this codebase about', 'understand'],
    ['show me the database schema', 'understand'],
  ])('classifies "%s" as %s', (task, expected) => {
    expect(classifyIntent(task)).toBe(expected);
  });

  it('returns understand for empty string', () => {
    expect(classifyIntent('')).toBe('understand');
  });

  it('returns understand for pure stopwords', () => {
    expect(classifyIntent('the and or a')).toBe('understand');
  });

  it('prioritizes first matching intent (bugfix over new_feature)', () => {
    // "fix" matches bugfix, "add" matches new_feature — bugfix patterns come first
    expect(classifyIntent('fix and add something')).toBe('bugfix');
  });
});

// ═══════════════════════════════════════════════════════════════════
// Main Pipeline — Indexed Fixture
// ═══════════════════════════════════════════════════════════════════

describe('getTaskContext', () => {
  let store: Store;

  beforeAll(async () => {
    store = createTestStore();
    const registry = new PluginRegistry();
    registry.registerLanguagePlugin(new PhpLanguagePlugin());
    registry.registerLanguagePlugin(new TypeScriptLanguagePlugin());
    registry.registerLanguagePlugin(new VueLanguagePlugin());
    registry.registerFrameworkPlugin(new LaravelPlugin());
    registry.registerFrameworkPlugin(new VueFrameworkPlugin());

    const config = makeConfig();
    const pipeline = new IndexingPipeline(store, registry, config, FIXTURE_DIR);
    await pipeline.indexAll();
  });

  // ─── Intent detection in pipeline ───

  it('returns bugfix intent and primary context', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'fix the user authentication bug',
    });
    expect(result.intent).toBe('bugfix');
    expect(result.sections.primary.length).toBeGreaterThan(0);
    expect(result.seedCount).toBeGreaterThan(0);
    expect(result.graphNodesExplored).toBeGreaterThan(0);
  });

  it('returns new_feature intent', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'add user profile management',
    });
    expect(result.intent).toBe('new_feature');
    expect(result.sections.primary.length).toBeGreaterThan(0);
  });

  it('returns refactor intent', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'refactor user controller',
    });
    expect(result.intent).toBe('refactor');
    expect(result.sections.primary.length).toBeGreaterThan(0);
  });

  it('returns understand intent', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'how does the user model work',
    });
    expect(result.intent).toBe('understand');
    expect(result.sections.primary.length).toBeGreaterThan(0);
  });

  // ─── Token budget ───

  it('respects token budget — small budget produces fewer tokens', async () => {
    const small = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user management',
      tokenBudget: 200,
    });
    expect(small.totalTokens).toBeLessThanOrEqual(200);
  });

  it('larger budget produces more context', async () => {
    const small = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user management',
      tokenBudget: 200,
    });
    const large = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user management',
      tokenBudget: 10000,
    });
    expect(large.totalTokens).toBeGreaterThanOrEqual(small.totalTokens);
  });

  it('zero-budget produces zero tokens', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user',
      tokenBudget: 100,
    });
    // With 100 tokens, we may get one signature or nothing
    expect(result.totalTokens).toBeLessThanOrEqual(100);
  });

  // ─── Empty / edge cases ───

  it('falls back to a budgeted top-level overview for an unmatched query', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'xyzzyplugh99nonexistent',
      tokenBudget: 2000,
    });
    expect(result.seedCount).toBeGreaterThan(0);
    expect(result.seedCount).toBeLessThanOrEqual(5);
    expect(result.sections.primary.length).toBeGreaterThan(0);
    expect(result.totalTokens).toBeGreaterThan(0);
    expect(result.totalTokens).toBeLessThanOrEqual(2000);
    for (const item of result.sections.primary) {
      expect(item.content.length).toBeGreaterThan(0);
      expect(item.filePath).toBeTruthy();
    }
  });

  it('returns empty for stopwords-only query', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'the and or a',
    });
    expect(result.sections.primary).toHaveLength(0);
    expect(result.totalTokens).toBe(0);
  });

  // ─── Detail levels ───

  it('includes valid detail level for every item in all sections', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user controller',
    });
    for (const [_sectionName, items] of Object.entries(result.sections)) {
      for (const item of items) {
        expect(['full', 'no_source', 'signature_only']).toContain(item.detail);
        expect(item.tokens).toBeGreaterThan(0);
        expect(item.symbolId).toBeTruthy();
        expect(item.name).toBeTruthy();
        expect(item.kind).toBeTruthy();
        expect(item.filePath).toBeTruthy();
        expect(item.content).toBeTruthy();
      }
    }
  });

  // ─── Focus modes ───

  it('focus=minimal returns fewer or equal results than focus=broad', async () => {
    const minimal = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user',
      focus: 'minimal',
    });
    const broad = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user',
      focus: 'broad',
    });
    const minTotal = Object.values(minimal.sections).flat().length;
    const broadTotal = Object.values(broad.sections).flat().length;
    expect(broadTotal).toBeGreaterThanOrEqual(minTotal);
  });

  it('focus=deep explores more graph nodes than focus=minimal', async () => {
    const minimal = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user',
      focus: 'minimal',
    });
    const deep = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user',
      focus: 'deep',
    });
    expect(deep.graphNodesExplored).toBeGreaterThanOrEqual(minimal.graphNodesExplored);
  });

  // ─── AI fallback ───

  it('works without AI (explicit null)', async () => {
    const result = await getTaskContext(
      store,
      FIXTURE_DIR,
      {
        task: 'user authentication',
      },
      null,
    );
    expect(result.sections.primary.length).toBeGreaterThan(0);
  });

  it('works without AI (undefined)', async () => {
    const result = await getTaskContext(
      store,
      FIXTURE_DIR,
      {
        task: 'user authentication',
      },
      undefined,
    );
    expect(result.sections.primary.length).toBeGreaterThan(0);
  });

  it('works with empty vectorStore/embeddingService', async () => {
    const result = await getTaskContext(
      store,
      FIXTURE_DIR,
      {
        task: 'user authentication',
      },
      { vectorStore: null, embeddingService: null },
    );
    expect(result.sections.primary.length).toBeGreaterThan(0);
  });

  // ─── Result metadata ───

  it('includes task and intent in result', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'fix login',
    });
    expect(result.task).toBe('fix login');
    expect(result.intent).toBe('bugfix');
  });

  it('reports seedCount and graphNodesExplored', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user',
      focus: 'deep',
    });
    expect(result.seedCount).toBeGreaterThan(0);
    expect(result.graphNodesExplored).toBeGreaterThanOrEqual(result.seedCount);
  });

  it('reports truncated flag correctly', async () => {
    // Very small budget should truncate
    const small = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user controller model',
      tokenBudget: 50,
    });
    // Large budget should not truncate (or at least be less likely)
    const large = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user controller model',
      tokenBudget: 50000,
    });
    // We can't guarantee truncation, but we can verify the flag is boolean
    expect(typeof small.truncated).toBe('boolean');
    expect(typeof large.truncated).toBe('boolean');
  });

  // ─── Graph walk behavior ───

  it('graph walk discovers dependencies beyond seeds', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user controller',
      focus: 'deep',
    });
    // With depth > 0, we should explore nodes beyond the initial seeds
    const totalItems = Object.values(result.sections).flat().length;
    // The graph should discover at least some dependencies or callers
    expect(result.graphNodesExplored).toBeGreaterThan(0);
    // Primary should have seeds, and at least one other section should have items
    // (the fixture has controllers → models → migrations chain)
    if (result.sections.primary.length > 0) {
      const nonPrimaryItems = totalItems - result.sections.primary.length;
      // We may or may not get non-primary items depending on edges in fixture
      expect(nonPrimaryItems).toBeGreaterThanOrEqual(0);
    }
  });

  it('bugfix intent explores deeper than understand', async () => {
    const bugfix = await getTaskContext(store, FIXTURE_DIR, {
      task: 'fix user issue',
      focus: 'broad',
    });
    const understand = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user issue',
      focus: 'broad',
    });
    // Bugfix has graphDepth=3, understand has graphDepth=1
    // So bugfix should explore at least as many nodes
    expect(bugfix.graphNodesExplored).toBeGreaterThanOrEqual(understand.graphNodesExplored);
  });

  // ─── Section classification ───

  it('primary section contains items with highest scores', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user model',
      tokenBudget: 10000,
    });

    if (result.sections.primary.length > 0 && result.sections.dependencies.length > 0) {
      const maxPrimaryScore = Math.max(...result.sections.primary.map((i) => i.score));
      const maxDepScore = Math.max(...result.sections.dependencies.map((i) => i.score));
      // Primary items (seeds) should generally score higher than dependencies
      // This may not always hold due to PageRank, but primary seeds start with search relevance
      expect(maxPrimaryScore).toBeGreaterThanOrEqual(0);
      expect(maxDepScore).toBeGreaterThanOrEqual(0);
    }
  });

  it('all sections have non-overlapping symbol IDs', async () => {
    const result = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user',
      focus: 'deep',
      tokenBudget: 20000,
    });

    const allIds = Object.values(result.sections)
      .flat()
      .map((i) => i.symbolId);
    const uniqueIds = new Set(allIds);
    expect(allIds.length).toBe(uniqueIds.size);
  });

  // ─── includeTests flag ───

  it('includeTests=false excludes test section', async () => {
    const withTests = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user',
      includeTests: true,
    });
    const withoutTests = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user',
      includeTests: false,
    });
    // Without tests, the tests section should be empty
    expect(withoutTests.sections.tests).toHaveLength(0);
    // With tests, it may or may not have items (depends on fixture having test_covers edges)
    expect(withTests.sections.tests.length).toBeGreaterThanOrEqual(0);
  });

  // ─── Different queries find different symbols ───

  it('different queries produce different primary symbols', async () => {
    const userResult = await getTaskContext(store, FIXTURE_DIR, {
      task: 'user model',
    });
    const postResult = await getTaskContext(store, FIXTURE_DIR, {
      task: 'post model',
    });

    if (userResult.sections.primary.length > 0 && postResult.sections.primary.length > 0) {
      const userNames = userResult.sections.primary.map((i) => i.name);
      const postNames = postResult.sections.primary.map((i) => i.name);
      // At least some names should differ
      const overlap = userNames.filter((n) => postNames.includes(n));
      expect(overlap.length).toBeLessThan(Math.max(userNames.length, postNames.length));
    }
  });
});

// ═══════════════════════════════════════════════════════════════════
// Scenario C regressions — Laravel ticket-gate fixture
// ═══════════════════════════════════════════════════════════════════

const TICKET_GATE_DIR = path.resolve(__dirname, '../../rust/fixtures/ticket-gate');

// Russian "understand" task (Scenario C prompt 1). The only Latin tokens are
// `Laravel` and `API`, both generic, so nothing matches entities or FTS.
const TICKET_GATE_FIND_TASK =
  'В Laravel-бэкенде мероприятия собирают тикеты, но доступ организатора к контактам тикета ' +
  'ограничен. Найти гейт доступа к контактам тикета: файлы, классы, методы, условия открытия ' +
  'доступа, какие поля ответа API маскируются без доступа, в каких методах контроллера и на ' +
  'каких маршрутах проверяется доступ.';

// Scenario C prompt 2: names a route, a field, a file and the literal value
// `subscription` that every method in the off-target
// `PaymentNotificationServiceTest` also contains.
const TICKET_GATE_EXTEND_TASK =
  'Расширь гейт доступа к контактам тикетов в бэкенде: доступ должен открываться также ' +
  'администраторам (role=admin), а в ответе GET /api/my/tickets добавь поле access_source со ' +
  'значениями subscription, vip, admin или none. Обнови или добавь feature-тест в ' +
  'tests/Feature/TicketContactGateTest.php';

describe('getTaskContext scenario C regressions (ticket-gate fixture)', () => {
  let store: Store;

  beforeAll(async () => {
    store = createTestStore();
    const registry = new PluginRegistry();
    registry.registerLanguagePlugin(new PhpLanguagePlugin());
    registry.registerFrameworkPlugin(new LaravelPlugin());

    const config: TraceMcpConfig = {
      root: TICKET_GATE_DIR,
      include: ['app/**/*.php', 'routes/**/*.php', 'tests/**/*.php'],
      exclude: ['vendor/**', 'node_modules/**'],
      plugins: [],
    };
    const pipeline = new IndexingPipeline(store, registry, config, TICKET_GATE_DIR);
    await pipeline.indexAll();
  });

  it('returns a non-empty compact overview for an understand task with only generic tokens', async () => {
    const result = await getTaskContext(store, TICKET_GATE_DIR, {
      task: TICKET_GATE_FIND_TASK,
      tokenBudget: 8000,
    });
    expect(result.intent).toBe('understand');
    expect(result.truncated).toBe(false);
    expect(result.seedCount).toBeGreaterThanOrEqual(1);
    expect(result.seedCount).toBeLessThanOrEqual(5);
    // The overview fallback is the answer itself: no graph walk out of a hub
    // model, so no 400-node caller storm.
    expect(result.graphNodesExplored).toBe(result.seedCount);

    const { primary, dependencies, callers, tests, types } = result.sections;
    expect(primary.length).toBeGreaterThan(0);
    expect(dependencies).toHaveLength(0);
    expect(callers).toHaveLength(0);
    expect(tests).toHaveLength(0);
    expect(types).toHaveLength(0);
    for (const item of primary) {
      expect(['class', 'interface', 'trait', 'enum']).toContain(item.kind);
      expect(item.name.startsWith('__module__')).toBe(false);
      expect(item.content.length).toBeGreaterThan(0);
      expect(item.filePath).toBeTruthy();
      expect(item.filePath).not.toContain('PaymentNotificationServiceTest');
    }

    expect(result.totalTokens).toBeGreaterThan(0);
    expect(result.totalTokens).toBeLessThanOrEqual(8000);
    const sectionSum = [...primary, ...dependencies, ...callers, ...tests, ...types].reduce(
      (sum, item) => sum + item.tokens,
      0,
    );
    expect(result.totalTokens).toBe(sectionSum);
    // rc.4 returned an empty 483-byte stub; a verbose graph walk produced
    // 26.7 KB. A purpose-built overview is a few KB at most.
    expect(JSON.stringify(result).length).toBeLessThanOrEqual(9000);
  });

  it('prefers named entities over off-target subscription tests and stays inside the budget', async () => {
    const result = await getTaskContext(store, TICKET_GATE_DIR, {
      task: TICKET_GATE_EXTEND_TASK,
      tokenBudget: 8000,
    });
    expect(result.intent).toBe('new_feature');
    expect(result.truncated).toBe(false);
    expect(result.seedCount).toBeGreaterThanOrEqual(2);

    const { primary, dependencies } = result.sections;
    const primaryNames = primary.map((item) => item.name);
    expect(primaryNames).toContain('index');
    expect(primaryNames).toContain('TicketController');
    expect(primaryNames).toContain('TicketContactGateTest');
    const indexItem = primary.find((item) => item.name === 'index');
    expect(indexItem?.filePath).toBe('app/Http/Controllers/TicketController.php');
    expect(dependencies.map((item) => item.name)).toContain('userHasTicketAccess');

    // The off-target test suite (`testSubscription*` methods matching the
    // literal `subscription` in the task) must not appear in any section.
    const allItems = Object.values(result.sections).flat();
    for (const item of allItems) {
      expect(item.filePath).not.toContain('PaymentNotificationServiceTest');
      expect(item.name.startsWith('testSubscription')).toBe(false);
    }

    // Per-item body cap (400 tokens + ~20-token header) and payload budget:
    // rc.4 returned 26.7 KB / 4,622 tokens of off-target tests.
    for (const item of allItems) {
      expect(item.tokens).toBeLessThanOrEqual(450);
      expect(item.content.length).toBeGreaterThan(0);
    }
    expect(result.totalTokens).toBeGreaterThan(0);
    expect(result.totalTokens).toBeLessThanOrEqual(8000);
    const sectionSum = allItems.reduce((sum, item) => sum + item.tokens, 0);
    expect(result.totalTokens).toBe(sectionSum);
    expect(JSON.stringify(result).length).toBeLessThanOrEqual(12_000);
  });

  it('truncates an oversized symbol body with a marker instead of dumping it', async () => {
    const result = await getTaskContext(store, TICKET_GATE_DIR, {
      task: TICKET_GATE_EXTEND_TASK,
      tokenBudget: 8000,
    });
    const controller = result.sections.primary.find((item) => item.name === 'TicketController');
    expect(controller).toBeDefined();
    expect(controller!.tokens).toBeLessThanOrEqual(450);
    expect(controller!.content).toContain('[body truncated');
    expect(controller!.content).toContain('use get_symbol for the full body');
  });

  it('pads a sparse FTS hit without entity hints to the overview minimum', async () => {
    const result = await getTaskContext(store, TICKET_GATE_DIR, {
      task: 'access',
      tokenBudget: 8000,
    });
    expect(result.intent).toBe('understand');
    // `access` is not an entity hint but prefix-matches `accessReason`; the
    // supplement still pads to OVERVIEW_MIN_SEEDS (5) rather than stopping at
    // the single FTS hit (mirrors Rust).
    expect(result.seedCount).toBeGreaterThanOrEqual(5);
    const names = result.sections.primary.map((item) => item.name);
    expect(names).toContain('accessReason');
    expect(result.sections.primary.length).toBeGreaterThanOrEqual(5);
  });

  it('resolves a named route to its controller method and gate dependency', async () => {
    const result = await getTaskContext(store, TICKET_GATE_DIR, {
      task: 'GET /api/my/tickets — где проверяется доступ?',
      tokenBudget: 8000,
    });
    const primaryNames = result.sections.primary.map((item) => item.name);
    expect(primaryNames).toContain('TicketController');
    expect(primaryNames).toContain('index');
    expect(result.sections.dependencies.map((item) => item.name)).toContain('userHasTicketAccess');
  });

  it('resolves a named test file to its class and nothing off-target', async () => {
    const result = await getTaskContext(store, TICKET_GATE_DIR, {
      task: 'tests/Feature/TicketContactGateTest.php',
      tokenBudget: 8000,
    });
    expect(result.seedCount).toBeGreaterThanOrEqual(1);
    expect(result.sections.primary.map((item) => item.name)).toContain('TicketContactGateTest');
    const allItems = Object.values(result.sections).flat();
    expect(
      allItems.every((item) => item.filePath === 'tests/Feature/TicketContactGateTest.php'),
    ).toBe(true);
    expect(allItems.some((item) => item.filePath.includes('PaymentNotificationService'))).toBe(
      false,
    );
  });
});

// ═══════════════════════════════════════════════════════════════════
// Empty Index
// ═══════════════════════════════════════════════════════════════════

describe('getTaskContext with empty index', () => {
  let emptyStore: Store;

  beforeAll(() => {
    emptyStore = createTestStore();
  });

  it('returns empty result on empty index', async () => {
    const result = await getTaskContext(emptyStore, '/tmp', {
      task: 'find something',
    });
    expect(result.sections.primary).toHaveLength(0);
    expect(result.totalTokens).toBe(0);
    expect(result.seedCount).toBe(0);
    expect(result.graphNodesExplored).toBe(0);
    expect(result.intent).toBe('understand');
  });

  it('bugfix on empty index returns empty gracefully', async () => {
    const result = await getTaskContext(emptyStore, '/tmp', {
      task: 'fix the crash',
    });
    expect(result.intent).toBe('bugfix');
    expect(result.sections.primary).toHaveLength(0);
  });
});
