import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import type { TraceMcpConfig } from '../../src/config.js';
import type { Store } from '../../src/db/store.js';
import { LaravelPlugin } from '../../src/indexer/plugins/integration/framework/laravel/index.js';
import { MarkdownLanguagePlugin } from '../../src/indexer/plugins/language/markdown/index.js';
import { PhpLanguagePlugin } from '../../src/indexer/plugins/language/php/index.js';
import { TypeScriptLanguagePlugin } from '../../src/indexer/plugins/language/typescript/index.js';
import { IndexingPipeline } from '../../src/indexer/pipeline.js';
import { PluginRegistry } from '../../src/plugin-api/registry.js';
import { formatPackForModel, getTaskPack } from '../../src/tools/navigation/task-pack.js';
import { estimateTokensCalibrated } from '../../src/utils/token-counter.js';
import { createTestStore, createTmpFixture, removeTmpDir } from '../test-utils.js';

const PRICE = 'app/Helpers/PriceHelper.php';
const CONTROLLER = 'app/Http/Controllers/OrderController.php';

/** Long enough that a wide pack and a focused one cannot be confused. */
const filler = (word: string) =>
  Array.from(
    { length: 60 },
    (_, i) => `    public function ${word}${i}($price) { return $price; }`,
  ).join('\n');

const php = (namespace: string, body: string) => `<?php\n\nnamespace ${namespace};\n\n${body}\n`;

let root: string;
let store: Store;

beforeAll(async () => {
  root = createTmpFixture({
    [PRICE]: php(
      'App\\Helpers',
      `class PriceHelper\n{\n    public static function discounted(float $price, float $percent): float\n    {\n        return $price * (1 - $percent / 100);\n    }\n}`,
    ),
    [CONTROLLER]: php(
      'App\\Http\\Controllers',
      `use App\\Models\\Buyer;\n\nclass OrderController\n{\n    public function index(Buyer $buyer)\n    {\n        return $buyer->isCleared();\n    }\n\n${filler('orderPrice')}\n}`,
    ),
    'app/Models/Buyer.php': php(
      'App\\Models',
      `class Buyer\n{\n${filler('buyerPrice')}\n    public function isCleared(): bool\n    {\n        return $this->settled_at !== null;\n    }\n}`,
    ),
    'app/Support/Ext.php': php(
      'App\\Support',
      `class Ext\n{\n${filler('extension')}\n    public function php() { return 1; }\n    public function toml() { return 2; }\n    public function isCleared() { return 3; }\n}`,
    ),
    'app/Services/HugeService.php': php(
      'App\\Services',
      `class HugeService\n{\n${filler('first')}\n${filler('second')}\n${filler('third')}\n${filler('fourth')}\n    public function hugeTotal($rows)\n    {\n        // Rows may be refunds.\n        return array_sum($rows);\n    }\n}`,
    ),
    'app/Models/Event.php': php('App\\Models', `class Event\n{\n${filler('eventPrice')}\n}`),
    ...Object.fromEntries(
      Array.from({ length: 14 }, (_, i) => [
        `app/Services/Price${i}Service.php`,
        php('App\\Services', `class Price${i}Service\n{\n${filler('discountedPrice')}\n}`),
      ]),
    ),
    'composer.json': JSON.stringify({ require: { 'laravel/framework': '^11.0' } }),
    'routes/api.php': `<?php\n\nuse App\\Http\\Controllers\\OrderController;\nuse Illuminate\\Support\\Facades\\Route;\n\nRoute::middleware(['auth:sanctum'])->group(function () {\n    Route::get('/orders', [OrderController::class, 'index']);\n});\n`,
  });
  store = createTestStore();
  const registry = new PluginRegistry();
  registry.registerLanguagePlugin(new PhpLanguagePlugin());
  registry.registerFrameworkPlugin(new LaravelPlugin());
  const config = {
    root,
    include: ['app/**/*.php', 'routes/**/*.php'],
    exclude: [],
    plugins: [],
  } as unknown as TraceMcpConfig;
  await new IndexingPipeline(store, registry, config, root).indexAll();
});

afterAll(() => removeTmpDir(root));

const pack = (task: string, extra: Record<string, unknown> = {}) =>
  getTaskPack(store, root, { task, verifyConfig: { checks: [] }, ...extra });
const file = (p: Awaited<ReturnType<typeof pack>>, name: string) =>
  p.files.find((f) => f.path === name);

describe('task pack for an agent', () => {
  // The Russian request pins the mode too: the English-only intent classifier
  // used to turn it into a question pack.
  it.each([
    'Fix PriceHelper::discounted so the discounted price is never negative',
    'Исправь `PriceHelper::discounted()`: цена не может быть отрицательной',
  ])('sizes an edit pack to the named symbol, not to the budget: %s', async (task) => {
    const agent = await pack(task);
    expect(agent.mode).toBe('edit');
    expect(file(agent, PRICE)).toMatchObject({ status: 'existing' });
    expect(file(agent, PRICE)?.truncated).toBeUndefined();
    const rest = agent.files.filter((f) => f.path !== PRICE);
    expect(rest.length).toBeLessThanOrEqual(4);
    for (const f of rest) expect(f.content.length).toBeLessThanOrEqual(800);

    // One-shot cannot look anything up, so it keeps the wide pack.
    const oneshot = await pack(task, { forPatch: true });
    expect(agent.estimatedTokens).toBeLessThan(oneshot.estimatedTokens / 2);
  });

  it.each([100, 1000, 3999, 4000, 5000, 14_000])(
    'keeps `related` inside a budget of %i and leaves room for the core file',
    async (tokenBudget) => {
      const p = await pack('Fix the order gate', { files: [CONTROLLER], tokenBudget });
      expect(p.tokenBudget).toBe(tokenBudget);
      if (tokenBudget >= 1000) expect(p.estimatedTokens).toBeLessThanOrEqual(tokenBudget);
      // A budget this small belongs to the files.
      if (tokenBudget < 4000) expect(p.related).toBeUndefined();
      else {
        const cost = estimateTokensCalibrated(JSON.stringify(p.related), 'conservative');
        expect(cost).toBeLessThanOrEqual(tokenBudget / 4);
        expect(file(p, CONTROLLER)?.content).toContain('$buyer->isCleared()');
      }
    },
  );

  it.each([
    'Fix the gate in OrderController.php',
    `Fix the gate in ${CONTROLLER}`,
    'Fix the gate in OrderController.php and note it in Cargo.toml',
  ])('does not read a file extension as a named symbol: %s', async (task) => {
    const p = await pack(task);
    expect(p.files[0]?.path).toBe(CONTROLLER);
    // `php` is also a function in the fixture; naming a file must not pull it in.
    const ext = file(p, 'app/Support/Ext.php');
    expect(ext === undefined || ext.truncated === true).toBe(true);
    // The controller's own calls still count, though two classes define isCleared:
    // the right body is in the pack once.
    expect(JSON.stringify(p).split('settled_at !== null')).toHaveLength(2);
  });

  it('finds the file that contains a text the task quotes', async () => {
    const p = await pack('The message "Rows may be refunds" is wrong, reword it');
    const hit = file(p, 'app/Services/HugeService.php');
    expect(p.files[0]?.path).toBe('app/Services/HugeService.php');
    expect(hit?.content).toContain('// Rows may be refunds.');
    expect(hit?.content.length).toBeLessThan(6000);
  });

  it('delivers the named function of a large file verbatim, not the file', async () => {
    const p = await pack('Fix hugeTotal so it never returns a negative number');
    const huge = file(p, 'app/Services/HugeService.php');
    expect(huge?.truncated).toBe(true);
    expect(huge?.content).toContain(
      '    public function hugeTotal($rows)\n    {\n        // Rows may be refunds.\n        return array_sum($rows);\n    }',
    );
    expect(huge?.content.length).toBeLessThan(2500);
  });

  it('pulls in the files that reference a type declared in a named source file', async () => {
    const localRoot = createTmpFixture({
      'app/Enums/Period.php': php(
        'App\\Enums',
        `enum Period: string\n{\n    case WEEK = 'week';\n}`,
      ),
      'app/Tools/Report.php': php(
        'App\\Tools',
        `use App\\Enums\\Period;\n\nclass Report\n{\n    public function periods(): array\n    {\n        return Period::cases();\n    }\n}`,
      ),
      ...Object.fromEntries(
        Array.from({ length: 8 }, (_, i) => [
          `app/Services/PeriodService${i}.php`,
          php(
            'App\\Services',
            `class PeriodService${i}\n{\n    public function period(): string { return 'period'; }\n}`,
          ),
        ]),
      ),
    });
    const localStore = createTestStore();
    const registry = new PluginRegistry();
    registry.registerLanguagePlugin(new PhpLanguagePlugin());
    registry.registerFrameworkPlugin(new LaravelPlugin());
    const config = {
      root: localRoot,
      include: ['app/**/*.php'],
      exclude: [],
      plugins: [],
    } as unknown as TraceMcpConfig;
    try {
      await new IndexingPipeline(localStore, registry, config, localRoot).indexAll();
      const oneShot = await getTaskPack(localStore, localRoot, {
        task:
          'Add a quarter period to the listening periods and make sure every place in the ' +
          'backend that lists them is up to date. Add a unit test in ' +
          'tests/Unit/Enums/PeriodTest.php.',
        verifyConfig: { checks: [] },
        forPatch: true,
      });
      const paths = oneShot.files.map((f) => f.path);
      expect(paths).toContain('app/Enums/Period.php');
      expect(paths).toContain('app/Tools/Report.php');
    } finally {
      removeTmpDir(localRoot);
    }
  });

  it('matches a symbol named by prose words and includes its usages, not docs or frontend', async () => {
    const localRoot = createTmpFixture({
      'app/Enums/ListeningPeriod.php': php(
        'App\\Enums',
        `enum ListeningPeriod: string\n{\n    case WEEK = 'week';\n    case MONTH = 'month';\n}`,
      ),
      'app/Ai/Tools/GetListeningStats.php': php(
        'App\\Ai\\Tools',
        `use App\\Enums\\ListeningPeriod;\n\nclass GetListeningStats\n{\n    public function schema(): array\n    {\n        return ListeningPeriod::cases();\n    }\n}`,
      ),
      'app/Services/ListeningStatisticsService.php': php(
        'App\\Services',
        `use App\\Enums\\ListeningPeriod;\n\nclass ListeningStatisticsService\n{\n    public function period(): ListeningPeriod\n    {\n        return ListeningPeriod::MONTH;\n    }\n}`,
      ),
      'app/Values/Statistics/ListeningStatistics.php': php(
        'App\\Values\\Statistics',
        `class ListeningStatistics\n{\n    public function summary(): string { return 'listening statistics'; }\n}`,
      ),
      'resources/assets/js/utils/listeningStatistics.ts':
        "export type ListeningPeriod = 'week' | 'month';\nexport const listeningStatistics = 1;\n",
      'docs/usage/listening-statistics.md':
        'A song counts as played once you have listened to a quarter of it.\n',
    });
    const localStore = createTestStore();
    const registry = new PluginRegistry();
    registry.registerLanguagePlugin(new PhpLanguagePlugin());
    registry.registerLanguagePlugin(new TypeScriptLanguagePlugin());
    registry.registerLanguagePlugin(new MarkdownLanguagePlugin());
    registry.registerFrameworkPlugin(new LaravelPlugin());
    const config = {
      root: localRoot,
      include: ['app/**/*.php', 'resources/**/*.ts', 'docs/**/*.md'],
      exclude: [],
      plugins: [],
    } as unknown as TraceMcpConfig;
    try {
      await new IndexingPipeline(localStore, registry, config, localRoot).indexAll();
      const p = await getTaskPack(localStore, localRoot, {
        task:
          'Add a listening period "quarter" to the listening statistics in the PHP backend: ' +
          'it covers the last 90 days, and its previous period starts 180 days ago. Make sure ' +
          'every place in the backend that lists the periods is up to date. Leave the frontend alone.',
        verifyConfig: { checks: [] },
        forPatch: true,
      });
      const paths = p.files.map((f) => f.path);
      expect(paths).toContain('app/Enums/ListeningPeriod.php');
      expect(paths).toContain('app/Ai/Tools/GetListeningStats.php');
      expect(paths).toContain('app/Services/ListeningStatisticsService.php');
      expect(paths).not.toContain('resources/assets/js/utils/listeningStatistics.ts');
      expect(paths).not.toContain('docs/usage/listening-statistics.md');
    } finally {
      removeTmpDir(localRoot);
    }
  });

  it('offers the real file when a caller guesses its directory', async () => {
    const guess = 'app/PriceHelper.php';
    const p = await pack('Fix the negative price', { files: [guess] });
    expect(file(p, PRICE)?.content).toContain('function discounted');
    expect(p.allowedPaths).toEqual(expect.arrayContaining([guess, PRICE]));
  });

  it('does not read an ordinary word as the name of a capitalized file', async () => {
    const top = async (task: string) => (await pack(task)).files[0]?.path;
    expect(await top('Explain which order access an event buyer needs in the controller')).toBe(
      CONTROLLER,
    );
    expect(await top('Explain what Event does')).toBe('app/Models/Event.php');
  });

  it('attaches called methods and routes of the core files within the budget', async () => {
    const p = await pack('Fix the order gate', { files: [CONTROLLER] });
    expect(p.related?.calls).toEqual([
      expect.objectContaining({
        symbol: 'isCleared',
        path: 'app/Models/Buyer.php',
        source: expect.stringContaining('settled_at !== null'),
      }),
    ]);
    expect(p.related?.routes).toEqual([
      'GET /orders -> OrderController::index [auth:sanctum] (routes/api.php)',
    ]);
    expect(p.estimatedTokens).toBeLessThanOrEqual(p.tokenBudget);
    const view = formatPackForModel(p);
    expect(view).toContain('## Called: isCleared (app/Models/Buyer.php:');
    expect(view).toContain('GET /orders -> OrderController::index');

    // A related file already shown in the pack is not repeated under `related`.
    const wide = await pack('Fix OrderController so an unpaid order is refused');
    expect(JSON.stringify(wide).split('settled_at !== null')).toHaveLength(2);
  });
});
