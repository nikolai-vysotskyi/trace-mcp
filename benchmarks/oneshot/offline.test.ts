/**
 * Pure invariants for the offline deterministic one-shot runner benchmark.
 *
 * No model, network, mock server, or built package is used: these tests pin
 * the committed scenario results against the golden scenarios and exercise the
 * normalization/diff/threshold helpers the live `run-offline.ts --check`
 * relies on. The real end-to-end run (real `runOneshot` against a local mock
 * OpenAI-compatible server) is `pnpm exec tsx benchmarks/oneshot/run-offline.ts
 * --check`, which needs no build and never touches `~/.trace`.
 */
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import {
  aggregatePromptHash,
  checkScenarioExpectation,
  diffOfflineResults,
  measureRequest,
  normalizePromptText,
  OFFLINE_SCHEMA,
  OFFLINE_THRESHOLDS_SCHEMA,
  PROMPT_PACK_ID_PLACEHOLDER,
  PROMPT_ROOT_PLACEHOLDER,
  sha256Hex,
  sumUsage,
  validateOfflineInvariants,
  validateOfflineThresholds,
  type OfflineBenchResult,
  type OfflineThresholds,
  type ScenarioResult,
} from './offline-lib.js';
import { OFFLINE_SCENARIOS } from './offline-scenarios.js';

const HERE = import.meta.dirname;
const results = JSON.parse(
  readFileSync(join(HERE, 'results-offline.json'), 'utf8'),
) as OfflineBenchResult;
const thresholds = JSON.parse(
  readFileSync(join(HERE, 'offline-thresholds.json'), 'utf8'),
) as OfflineThresholds;

function clone<T>(value: T): T {
  return JSON.parse(JSON.stringify(value)) as T;
}

describe('offline oneshot committed results', () => {
  it('satisfies every invariant and threshold', () => {
    expect(results.schema).toBe(OFFLINE_SCHEMA);
    expect(thresholds.schema).toBe(OFFLINE_THRESHOLDS_SCHEMA);
    expect(validateOfflineInvariants(results)).toEqual([]);
    expect(validateOfflineThresholds(results, results, thresholds)).toEqual([]);
    expect(thresholds.maxPromptTokenGrowthPct).toBeGreaterThan(0);
    expect(thresholds.strictPrompt).toBe(false);
    expect(results.summary.scenarioCount).toBe(results.scenarios.length);
    expect(results.summary.totalModelCalls).toBe(
      results.scenarios.reduce((sum, scenario) => sum + scenario.result.modelCalls, 0),
    );
    expect(results.summary.totalPromptTokensO200k).toBe(
      results.scenarios.reduce((sum, scenario) => sum + scenario.promptTokensO200k, 0),
    );
  });

  it('covers the golden scenarios one-to-one with matching expectations', () => {
    expect(results.scenarios).toHaveLength(OFFLINE_SCENARIOS.length);
    expect(results.scenarios.map((scenario) => scenario.id)).toEqual(
      OFFLINE_SCENARIOS.map((scenario) => scenario.id),
    );
    for (const scenario of OFFLINE_SCENARIOS) {
      const committed = results.scenarios.find((entry) => entry.id === scenario.id);
      expect(committed, `missing committed scenario ${scenario.id}`).toBeDefined();
      expect(committed!.scenario.replies).toBe(scenario.replies.length);
      expect(committed!.expected).toEqual(scenario.expected);
      expect(committed!.task).toBe(scenario.task);
      expect(committed!.mode).toBe(scenario.mode);
      expect(scenario.replies.length).toBeGreaterThan(0);
      const usage = sumUsage(scenario.replies);
      expect(committed!.scenario.fakeUsage).toEqual(usage);
      expect(committed!.result.tokens).toEqual(usage);
      expect(checkScenarioExpectation(scenario, committed!.result, committed!.requests)).toEqual(
        [],
      );
      expect(committed!.promptHash).toBe(aggregatePromptHash(committed!.requests));
    }
  });

  it('keeps the scenario set honest about replies, modes and verify outcomes', () => {
    expect(new Set(OFFLINE_SCENARIOS.map((scenario) => scenario.id)).size).toBe(
      OFFLINE_SCENARIOS.length,
    );
    expect(OFFLINE_SCENARIOS.some((scenario) => scenario.mode === 'answer')).toBe(true);
    expect(OFFLINE_SCENARIOS.filter((scenario) => scenario.expectFeedbackOnRetry)).not.toHaveLength(
      0,
    );
    expect(OFFLINE_SCENARIOS.filter((scenario) => scenario.expectRepairOnRetry)).not.toHaveLength(
      0,
    );
    for (const scenario of OFFLINE_SCENARIOS) {
      expect(scenario.expected.modelCalls).toBe(scenario.replies.length);
      expect(scenario.expected.ok).toBe(true);
      if (scenario.mode === 'answer') {
        expect(scenario.expected.verify).toBeNull();
        expect(scenario.expected.attempts).toBe(0);
      } else {
        expect(scenario.expected.verify).not.toBeNull();
        expect(scenario.expected.verify!.changedFiles).toEqual(
          [...scenario.expected.verify!.changedFiles].sort(),
        );
      }
      for (const reply of scenario.replies) {
        expect(reply.usage.total_tokens).toBe(
          reply.usage.prompt_tokens + reply.usage.completion_tokens,
        );
      }
    }
    expect(results.summary.totalModelCalls).toBeGreaterThan(0);
    expect(results.summary.totalAttempts).toBeGreaterThan(0);
    expect(results.summary.totalPromptTokensO200k).toBeGreaterThan(0);
  });

  it('fails invariants on tampered tokens or duplicate scenario ids', () => {
    const badTokens = clone(results);
    badTokens.scenarios[0]!.result.tokens.prompt += 1;
    expect(validateOfflineInvariants(badTokens)).not.toEqual([]);

    const duplicate = clone(results);
    duplicate.scenarios[1]!.id = duplicate.scenarios[0]!.id;
    expect(validateOfflineInvariants(duplicate).join('\n')).toContain('duplicate scenario');

    const badHash = clone(results);
    badHash.scenarios[0]!.promptHash = 'not-a-hash';
    expect(validateOfflineInvariants(badHash).join('\n')).toContain('bad aggregate promptHash');
  });
});

describe('offline oneshot diff and threshold helpers', () => {
  it('treats prompt-only drift as tolerated prompt drift, not behavior drift', () => {
    const fresh = clone(results);
    fresh.scenarios[0]!.promptTokensO200k += 20;
    fresh.scenarios[0]!.promptHash = sha256Hex('changed prompt');
    const diff = diffOfflineResults(results, fresh);
    expect(diff.behaviorDiffs).toEqual([]);
    expect(diff.promptDiffs.length).toBeGreaterThan(0);
    expect(diff.promptDiffs[0]).toContain(fresh.scenarios[0]!.id);
  });

  it('reports behavior changes in model calls or verify outcomes', () => {
    const fresh = clone(results);
    fresh.scenarios[0]!.result.modelCalls += 1;
    expect(diffOfflineResults(results, fresh).behaviorDiffs.length).toBeGreaterThan(0);

    const verifyChanged = clone(results);
    verifyChanged.scenarios[0]!.result.verify!.ok = false;
    expect(diffOfflineResults(results, verifyChanged).behaviorDiffs.length).toBeGreaterThan(0);

    const missing = clone(results);
    missing.scenarios.pop();
    expect(diffOfflineResults(results, missing).behaviorDiffs.join('\n')).toContain(
      'scenario count',
    );
  });

  it('fails --check thresholds when prompt tokens grow beyond the limit', () => {
    const baseline = clone(results);
    const fresh = clone(results);
    const oldTokens = baseline.scenarios[0]!.promptTokensO200k;
    fresh.scenarios[0]!.promptTokensO200k = Math.ceil(
      oldTokens * (1 + (thresholds.maxPromptTokenGrowthPct + 1) / 100),
    );
    const errors = validateOfflineThresholds(fresh, baseline, thresholds);
    expect(errors.join('\n')).toContain(fresh.scenarios[0]!.id);
    expect(errors.join('\n')).toContain('prompt grew');

    const atLimit = clone(results);
    atLimit.scenarios[0]!.promptTokensO200k = Math.floor(
      oldTokens * (1 + thresholds.maxPromptTokenGrowthPct / 100),
    );
    expect(validateOfflineThresholds(atLimit, baseline, thresholds)).toEqual([]);
  });

  it('checks scenario expectations against altered results and requests', () => {
    const scenario = OFFLINE_SCENARIOS[0]!;
    const committed = results.scenarios[0]!;
    const result: ScenarioResult = clone(committed.result);
    const requests = clone(committed.requests);
    expect(checkScenarioExpectation(scenario, result, requests)).toEqual([]);

    result.attempts += 1;
    result.tokens.total += 5;
    expect(checkScenarioExpectation(scenario, result, requests).length).toBeGreaterThanOrEqual(2);

    const retryScenario = OFFLINE_SCENARIOS.find((entry) => entry.expectFeedbackOnRetry)!;
    const retryCommitted = results.scenarios.find((entry) => entry.id === retryScenario.id)!;
    const strippedRequests = clone(retryCommitted.requests).map((request) => ({
      ...request,
      containsFeedback: false,
      containsRepair: false,
    }));
    expect(
      checkScenarioExpectation(retryScenario, retryCommitted.result, strippedRequests).join('\n'),
    ).toContain('no verify-feedback retry request observed');
  });
});

describe('offline prompt normalization', () => {
  const root = '/tmp/trace-oneshot-bench-fixture-abc';

  it('replaces fixture root, packId, logRef and createdAt with fixed placeholders', () => {
    const text = [
      `root=${root}`,
      '"packId":"0123456789abcdef"',
      `"logRef":"${root}/.trace/log.jsonl"`,
      '"createdAt":"2026-12-25T01:02:03.004Z"',
      `other=${root}/src/app.js`,
    ].join(' ');
    const normalized = normalizePromptText(text, root);
    expect(normalized).toContain(`root=${PROMPT_ROOT_PLACEHOLDER}`);
    expect(normalized).toContain(`"packId":"${PROMPT_PACK_ID_PLACEHOLDER}"`);
    expect(normalized).toContain('"logRef":"<LOG_REF>"');
    expect(normalized).toContain('"createdAt":"<TS>"');
    expect(normalized).not.toContain(root);
    expect(normalized).not.toContain('0123456789abcdef');
  });

  it('keeps request tokens and hashes stable across equivalent temp roots', () => {
    const messages = [
      { role: 'system', content: `You are in ${root}. Work carefully.` },
      { role: 'user', content: `Context root ${root}; {"packId":"0123456789abcdef"}.` },
    ];
    const a = measureRequest(0, messages, root);
    const b = measureRequest(
      0,
      [
        { role: 'system', content: 'You are in /tmp/other-root. Work carefully.' },
        { role: 'user', content: 'Context root /tmp/other-root; {"packId":"fedcba9876543210"}.' },
      ],
      '/tmp/other-root',
    );
    expect(a.promptHash).toBe(b.promptHash);
    expect(a.promptTokensO200k).toBe(b.promptTokensO200k);
    expect(a.promptTokensO200k).toBe(a.systemTokens + a.userTokens);
    expect(a.promptHash).toMatch(/^[0-9a-f]{64}$/);
    expect(a.containsFeedback).toBe(false);
    expect(a.containsRepair).toBe(false);
  });

  it('marks feedback and repair requests and changes the hash when text changes', () => {
    const feedback = measureRequest(
      1,
      [
        { role: 'system', content: 'system' },
        {
          role: 'user',
          content: 'Previous attempt failed verify_patch: syntax error.\nnot a valid patch JSON',
        },
      ],
      root,
    );
    const first = measureRequest(0, [{ role: 'user', content: 'plain prompt' }], root);
    expect(feedback.containsFeedback).toBe(true);
    expect(feedback.containsRepair).toBe(true);
    expect(feedback.promptHash).not.toBe(first.promptHash);
    expect(aggregatePromptHash([first])).not.toBe(aggregatePromptHash([first, feedback]));
    expect(aggregatePromptHash([])).toBe(sha256Hex(''));
  });
});
