import fs from 'node:fs';
import path from 'node:path';
import { encode as encodeO200k } from 'gpt-tokenizer/encoding/o200k_base';
import { afterAll, beforeAll, describe, expect, it } from 'vitest';
import type { TraceMcpConfig } from '../../src/config.js';
import type { Store } from '../../src/db/store.js';
import { IndexingPipeline } from '../../src/indexer/pipeline.js';
import { LaravelPlugin } from '../../src/indexer/plugins/integration/framework/laravel/index.js';
import { PhpLanguagePlugin } from '../../src/indexer/plugins/language/php/index.js';
import { PluginRegistry } from '../../src/plugin-api/registry.js';
import {
  formatPackForModel,
  getTaskPack,
  type TaskPackOutput,
} from '../../src/tools/navigation/task-pack.js';
import { estimateTokensCalibrated } from '../../src/utils/token-counter.js';
import { createTestStore, createTmpDir, removeTmpDir, writeFixtureFile } from '../test-utils.js';

// Baseline measured on origin/master (fd79af831) with the same fixture:
// p1@16000 accurate=6134, p2@16000 accurate=10744, p2@16000 estimated=12136.
// New structural summaries, selection filters and calibrated estimates cut
// p2@16000 by ~40% while keeping key files full and all snippets non-empty.
const BASELINE = {
  p1Accurate16000: 6134,
  p2Accurate16000: 10744,
  p2Estimated16000: 12136,
} as const;

const P1 =
  'В Laravel-бэкенде мероприятия собирают лиды, но доступ организатора к контактам лида ' +
  'ограничен. Объясни, где и как реализован этот гейт доступа: укажи конкретные файлы, ' +
  'классы и методы, условия, при которых доступ открывается, и какие именно поля ответа ' +
  'API маскируются без доступа. Отметь, в каких методах контроллера и на каких маршрутах ' +
  'применяется эта проверка. Ничего не меняй в коде.';
const P2 =
  'Расширь гейт доступа к контактам лидов в бэкенде: доступ должен открываться также ' +
  'администраторам (role=admin), а в ответе GET /api/my/leads добавь поле access_reason ' +
  'со значениями subscription, vip, admin или none. Обнови или добавь feature-тест в ' +
  'tests/Feature/LeadContactGateTest.php на администратора. Проверь синтаксис изменённых ' +
  'PHP-файлов через php -l (не запускай phpunit и не трогай БД).';

const CONTROLLER = 'app/Http/Controllers/LeadController.php';
const GATE_TEST = 'tests/Feature/LeadContactGateTest.php';

let fixtureRoot = '';
let store: Store;

function accurateTokens(pack: TaskPackOutput): number {
  return estimateTokensCalibrated(JSON.stringify(pack), 'accurate');
}

const o200kTokens = (text: string): number => encodeO200k(text).length;

/** o200k token decomposition: JSON escaping/meta vs raw text model view. */
function decomposition(pack: TaskPackOutput): Record<string, number> {
  const json = JSON.stringify(pack);
  const modelText = formatPackForModel(pack);
  const rawContentTokens = pack.files.reduce((sum, f) => sum + o200kTokens(f.content), 0);
  const escapingTokens = pack.files.reduce(
    (sum, f) => sum + Math.max(0, o200kTokens(JSON.stringify(f.content)) - o200kTokens(f.content)),
    0,
  );
  const jsonTokens = o200kTokens(json);
  const modelTokens = o200kTokens(modelText);
  return {
    jsonTokens,
    rawContentTokens,
    escapingTokens,
    envelopeAndMetaTokens: jsonTokens - rawContentTokens - escapingTokens,
    modelTokens,
    modelSavingPct: Math.round(((jsonTokens - modelTokens) / Math.max(1, jsonTokens)) * 1000) / 10,
  };
}

function summary(pack: TaskPackOutput): Record<string, unknown> {
  return {
    mode: pack.mode,
    estimatedTokens: pack.estimatedTokens,
    accurateTokens: accurateTokens(pack),
    files: pack.files.length,
    full: pack.files.filter((f) => !f.truncated && f.status === 'existing').length,
    truncated: pack.files.filter((f) => f.truncated).length,
    controllerFull:
      pack.files.find((f) => f.path === CONTROLLER)?.truncated !== true &&
      pack.files.some((f) => f.path === CONTROLLER),
    gateTestFull:
      pack.files.find((f) => f.path === GATE_TEST)?.truncated !== true &&
      pack.files.some((f) => f.path === GATE_TEST),
  };
}

beforeAll(async () => {
  fixtureRoot = createTmpDir('trace-pack-metrics-');
  fs.cpSync(path.resolve(__dirname, '../../rust/fixtures/lead-gate'), fixtureRoot, {
    recursive: true,
  });
  const controllerPath = path.join(fixtureRoot, CONTROLLER);
  const originalController = fs.readFileSync(controllerPath, 'utf8');
  const padding = Array.from(
    { length: 260 },
    (_, i) => `    // legacy padding note ${i}: keep this handler readable for maintainers`,
  ).join('\n');
  fs.writeFileSync(controllerPath, originalController.replace(/\n}\s*$/, `\n${padding}\n}\n`));
  for (let i = 0; i < 10; i++) {
    const lines = Array.from(
      { length: 45 },
      (_, n) => `        // maintainer note ${n}: neutral padding for the model class`,
    ).join('\n');
    writeFixtureFile(
      fixtureRoot,
      `app/Models/PaddingModel${i}.php`,
      `<?php\n\nnamespace App\\Models;\n\n// subscription access_reason vip admin note\nclass PaddingModel${i}\n{\n${lines}\n}\n`,
    );
  }
  for (let i = 0; i < 24; i++) {
    const comment = Array.from(
      { length: 26 },
      (_, n) => `    // subscription access_reason admin vip note lead contact ${n}`,
    ).join('\n');
    writeFixtureFile(
      fixtureRoot,
      `app/Services/NoiseService${i}.php`,
      `<?php\n\nnamespace App\\Services;\n\nclass NoiseService${i}\n{\n${comment}\n    public function handleSubscription${i}($lead)\n    {\n        return $lead->access_reason ?? 'none';\n    }\n}\n`,
    );
  }
  for (let i = 0; i < 8; i++) {
    const body = Array.from(
      { length: 8 },
      (_, n) =>
        `    public function testSubscriptionAccess${i}_${n}(): void\n    {\n        $this->getJson('/api/my/leads')->assertOk();\n    }`,
    ).join('\n\n');
    writeFixtureFile(
      fixtureRoot,
      `tests/Feature/Noise${i}Test.php`,
      `<?php\n\nnamespace Tests\\Feature;\n\nuse Tests\\TestCase;\n\nclass Noise${i}Test extends TestCase\n{\n${body}\n}\n`,
    );
  }
  for (let i = 0; i < 4; i++) {
    writeFixtureFile(
      fixtureRoot,
      `database/migrations/2026_01_0${i}_add_access_columns.php`,
      `<?php\n\nuse Illuminate\\Database\\Migrations\\Migration;\n\nreturn new class extends Migration\n{\n    public function up(): void\n    {\n        // subscription access_reason admin vip lead contact ${i}\n    }\n};\n`,
    );
  }
  writeFixtureFile(
    fixtureRoot,
    'config/lead_gate.php',
    `<?php\n\nreturn [\n    'subscription' => true,\n    'access_reason' => 'admin',\n];\n`,
  );

  store = createTestStore();
  const registry = new PluginRegistry();
  registry.registerLanguagePlugin(new PhpLanguagePlugin());
  registry.registerFrameworkPlugin(new LaravelPlugin());
  const config: TraceMcpConfig = {
    root: fixtureRoot,
    include: [
      'app/**/*.php',
      'routes/**/*.php',
      'tests/**/*.php',
      'database/migrations/**/*.php',
      'config/**/*.php',
    ],
    exclude: ['vendor/**', 'node_modules/**'],
    plugins: [],
  };
  await new IndexingPipeline(store, registry, config, fixtureRoot).indexAll();
});

afterAll(() => {
  if (fixtureRoot) removeTmpDir(fixtureRoot);
});

describe('task pack metrics on Scenario C fixture (deterministic, no LLM)', () => {
  it('cuts pack tokens while keeping key files full and snippets meaningful', async () => {
    const packs = {
      p1_16k: await getTaskPack(store, fixtureRoot, {
        task: P1,
        verifyConfig: { checks: [] },
        tokenBudget: 16_000,
      }),
      p1_8k: await getTaskPack(store, fixtureRoot, {
        task: P1,
        verifyConfig: { checks: [] },
        tokenBudget: 8_000,
      }),
      p2_16k: await getTaskPack(store, fixtureRoot, {
        task: P2,
        verifyConfig: { checks: [] },
        tokenBudget: 16_000,
      }),
      p2_8k: await getTaskPack(store, fixtureRoot, {
        task: P2,
        verifyConfig: { checks: [] },
        tokenBudget: 8_000,
      }),
    };
    const metrics = Object.fromEntries(
      Object.entries(packs).map(([key, pack]) => [
        key,
        { ...summary(pack), decomposition: decomposition(pack) },
      ]),
    );
    console.log('task-pack-metrics', JSON.stringify({ baseline: BASELINE, current: metrics }));

    for (const pack of Object.values(packs)) {
      expect(pack.estimatedTokens).toBeLessThanOrEqual(pack.tokenBudget);
      expect(pack.estimatedTokens).toBe(
        estimateTokensCalibrated(JSON.stringify(pack), 'conservative'),
      );
      const accurate = accurateTokens(pack);
      expect(pack.estimatedTokens).toBeGreaterThanOrEqual(accurate);
      expect(pack.estimatedTokens / accurate).toBeLessThanOrEqual(1.3);
      // Model-facing plain-text view avoids JSON escaping and verifier fields.
      const d = decomposition(pack);
      expect(d.modelTokens).toBeLessThan(d.jsonTokens);
      expect(d.modelSavingPct).toBeGreaterThanOrEqual(5);
    }
    expect(decomposition(packs.p2_16k).modelSavingPct).toBeGreaterThanOrEqual(10);

    // Default existing-repo budget cut (~40% on the Scenario C edit prompt).
    expect(accurateTokens(packs.p2_16k)).toBeLessThanOrEqual(
      Math.round(BASELINE.p2Accurate16000 * 0.7),
    );
    expect(packs.p2_16k.estimatedTokens).toBeLessThanOrEqual(
      Math.round(BASELINE.p2Estimated16000 * 0.7),
    );
    // 0.96, not 0.95: `related` (routes, ~55 tokens here) is in the pack on
    // purpose, because looking it up costs an agent a whole extra turn.
    expect(accurateTokens(packs.p1_16k)).toBeLessThanOrEqual(
      Math.round(BASELINE.p1Accurate16000 * 0.96),
    );

    // Quality coverage: key files full even at the tighter 8k budget.
    for (const pack of [packs.p1_16k, packs.p1_8k]) {
      const controller = pack.files.find((f) => f.path === CONTROLLER);
      expect(controller?.content).toContain('public function userHasLeadAccess');
      expect(controller?.truncated).toBeUndefined();
    }
    for (const pack of [packs.p2_16k, packs.p2_8k]) {
      const controller = pack.files.find((f) => f.path === CONTROLLER);
      expect(controller?.content).toContain('public function accessReason');
      expect(controller?.truncated).toBeUndefined();
      const gateTest = pack.files.find((f) => f.path === GATE_TEST);
      expect(gateTest?.content).toContain('LeadContactGateTest');
      expect(gateTest?.truncated).toBeUndefined();
      // Route hint keeps the route definition file.
      expect(pack.files.some((f) => f.path === 'routes/api.php')).toBe(true);
      // Off-target tests/migrations/configs are gone.
      const paths = pack.files.map((f) => f.path);
      expect(paths.some((p) => p.includes('PaymentNotificationServiceTest'))).toBe(false);
      expect(paths.some((p) => p.includes('migrations/'))).toBe(false);
      expect(paths.some((p) => p.startsWith('config/'))).toBe(false);
      // Every truncated entry still carries meaningful summary text.
      for (const file of pack.files.filter((f) => f.truncated)) {
        expect(file.content.length).toBeGreaterThan(0);
        expect(file.content).not.toContain('subscription access_reason admin vip note');
      }
    }
  });
});
