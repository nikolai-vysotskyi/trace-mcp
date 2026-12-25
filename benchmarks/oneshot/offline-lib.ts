/**
 * Pure data model + helpers for the offline deterministic one-shot benchmark.
 *
 * No model is called: the runner is pointed at an in-process mock
 * OpenAI-compatible server that replays golden responses, and the provider
 * `usage` numbers are the scenario's fixed fake usage. Prompt tokens are also
 * measured locally with o200k_base so prompt-size drift is visible even though
 * the provider usage is fixed.
 */
import { createHash } from 'node:crypto';
import { countTokens, TOKENIZER_ID } from '../token-economy/lib/tokenize.js';

export const OFFLINE_SCHEMA = 'oneshot-offline-bench/v1';
export const OFFLINE_THRESHOLDS_SCHEMA = 'oneshot-offline-thresholds/v1';
export const PROMPT_ROOT_PLACEHOLDER = '<ROOT>';
export const PROMPT_PACK_ID_PLACEHOLDER = '0000000000000000';

export interface FakeUsage {
  prompt_tokens: number;
  completion_tokens: number;
  total_tokens: number;
  completion_tokens_details?: { reasoning_tokens: number };
}

export interface GoldenReply {
  /** Assistant message content. */
  content: string;
  usage: FakeUsage;
}

export interface ScenarioFixture {
  /** Relative path -> UTF-8 content written into a temp git repo before indexing. */
  files: Record<string, string>;
}

export interface ScenarioExpected {
  ok: boolean;
  modelCalls: number;
  attempts: number;
  verify: { ok: boolean; applied: boolean; changedFiles: string[] } | null;
  /** Answer-mode substring; not used in patch scenarios. */
  answerContains?: string;
}

export interface OfflineScenario {
  id: string;
  description: string;
  task: string;
  mode: 'patch' | 'answer';
  tokenBudget?: number;
  maxAttempts?: number;
  fixture: ScenarioFixture;
  replies: GoldenReply[];
  expected: ScenarioExpected;
  /** Whether any request after the first should carry verify feedback. */
  expectFeedbackOnRetry?: boolean;
  /** Whether any request after the first should carry a parse/validation repair message. */
  expectRepairOnRetry?: boolean;
}

export interface ScenarioRequestMetric {
  index: number;
  systemChars: number;
  userChars: number;
  systemTokens: number;
  userTokens: number;
  promptTokensO200k: number;
  promptHash: string;
  containsFeedback: boolean;
  containsRepair: boolean;
}

export interface ScenarioResult {
  ok: boolean;
  modelCalls: number;
  attempts: number;
  tokens: { prompt: number; completion: number; reasoning: number; total: number };
  verify: {
    ok: boolean;
    applied: boolean;
    changedFiles: string[];
    next: string;
    error?: string;
  } | null;
  answer?: string;
  error?: string;
}

export interface OfflineScenarioResult {
  id: string;
  description: string;
  task: string;
  mode: 'patch' | 'answer';
  tokenBudget: number | null;
  scenario: {
    replies: number;
    fakeUsage: { prompt: number; completion: number; reasoning: number; total: number };
  };
  expected: ScenarioExpected;
  result: ScenarioResult;
  requests: ScenarioRequestMetric[];
  promptHash: string;
  promptTokensO200k: number;
  fixtureFiles: string[];
}

export interface OfflineThresholds {
  schema: typeof OFFLINE_THRESHOLDS_SCHEMA;
  /** Fresh prompt tokens may grow at most this % vs committed before --check fails. */
  maxPromptTokenGrowthPct: number;
  /** Default false: prompt hash/token drift is reported + tolerated; behavior must match. */
  strictPrompt: boolean;
}

export interface OfflineBenchResult {
  schema: typeof OFFLINE_SCHEMA;
  measuredAt: string;
  runner: string;
  model: string;
  tokenizer: string;
  normalization: string;
  scenarios: OfflineScenarioResult[];
  summary: {
    scenarioCount: number;
    totalModelCalls: number;
    totalAttempts: number;
    totalPromptTokensO200k: number;
    fakeUsageTotals: { prompt: number; completion: number; reasoning: number; total: number };
  };
}

// ── prompt normalization / hashing ─────────────────────────────────────────

export function normalizePromptText(text: string, root: string): string {
  const posixRoot = root.replaceAll('\\', '/');
  return text
    .split(root)
    .join(PROMPT_ROOT_PLACEHOLDER)
    .split(posixRoot)
    .join(PROMPT_ROOT_PLACEHOLDER)
    .replace(/"packId"\s*:\s*"[0-9a-f]{16}"/g, `"packId":"${PROMPT_PACK_ID_PLACEHOLDER}"`)
    .replace(/("logRef"\s*:\s*)"[^"]*"/g, '$1"<LOG_REF>"')
    .replace(/"createdAt"\s*:\s*"[^"]*"/g, '"createdAt":"<TS>"');
}

export function sha256Hex(text: string): string {
  return createHash('sha256').update(text, 'utf8').digest('hex');
}

export function measureRequest(
  index: number,
  messages: Array<{ role: string; content: string }>,
  root: string,
): ScenarioRequestMetric {
  const system = messages.find((m) => m.role === 'system')?.content ?? '';
  const user = messages.find((m) => m.role === 'user')?.content ?? '';
  const normalizedSystem = normalizePromptText(system, root);
  const normalizedUser = normalizePromptText(user, root);
  const systemTokens = countTokens(normalizedSystem);
  const userTokens = countTokens(normalizedUser);
  return {
    index,
    systemChars: normalizedSystem.length,
    userChars: normalizedUser.length,
    systemTokens,
    userTokens,
    promptTokensO200k: systemTokens + userTokens,
    promptHash: sha256Hex(`${normalizedSystem}\u0000${normalizedUser}`),
    containsFeedback: normalizedUser.includes('Previous attempt failed'),
    containsRepair: normalizedUser.includes('not a valid patch JSON'),
  };
}

export function aggregatePromptHash(requests: ScenarioRequestMetric[]): string {
  return sha256Hex(requests.map((r) => r.promptHash).join('\n'));
}

// ── fake usage aggregation ─────────────────────────────────────────────────

export function sumUsage(replies: GoldenReply[]): {
  prompt: number;
  completion: number;
  reasoning: number;
  total: number;
} {
  let prompt = 0;
  let completion = 0;
  let reasoning = 0;
  let total = 0;
  for (const reply of replies) {
    prompt += reply.usage.prompt_tokens;
    completion += reply.usage.completion_tokens;
    reasoning += reply.usage.completion_tokens_details?.reasoning_tokens ?? 0;
    total += reply.usage.total_tokens;
  }
  return { prompt, completion, reasoning, total };
}

// ── invariants / expectations ──────────────────────────────────────────────

export function validateOfflineInvariants(result: OfflineBenchResult): string[] {
  const errors: string[] = [];
  if (result.schema !== OFFLINE_SCHEMA) errors.push(`unexpected schema ${String(result.schema)}`);
  if (result.tokenizer !== TOKENIZER_ID) errors.push(`unexpected tokenizer ${result.tokenizer}`);
  if (result.scenarios.length === 0) errors.push('no scenarios');
  const ids = new Set<string>();
  for (const scenario of result.scenarios) {
    if (ids.has(scenario.id)) errors.push(`duplicate scenario ${scenario.id}`);
    ids.add(scenario.id);
    const t = scenario.result.tokens;
    if (t.prompt !== scenario.scenario.fakeUsage.prompt)
      errors.push(`${scenario.id}: prompt tokens != fake usage sum`);
    if (t.completion !== scenario.scenario.fakeUsage.completion)
      errors.push(`${scenario.id}: completion tokens != fake usage sum`);
    if (t.reasoning !== scenario.scenario.fakeUsage.reasoning)
      errors.push(`${scenario.id}: reasoning tokens != fake usage sum`);
    if (t.total !== scenario.scenario.fakeUsage.total)
      errors.push(`${scenario.id}: total tokens != fake usage sum`);
    if (scenario.requests.length !== scenario.result.modelCalls)
      errors.push(`${scenario.id}: request count != modelCalls`);
    if (scenario.requests.some((r) => !/^[0-9a-f]{64}$/.test(r.promptHash)))
      errors.push(`${scenario.id}: bad request promptHash`);
    if (!/^[0-9a-f]{64}$/.test(scenario.promptHash))
      errors.push(`${scenario.id}: bad aggregate promptHash`);
    if (
      scenario.promptTokensO200k !== scenario.requests.reduce((s, r) => s + r.promptTokensO200k, 0)
    )
      errors.push(`${scenario.id}: promptTokensO200k mismatch`);
    if (scenario.scenario.replies < scenario.requests.length)
      errors.push(`${scenario.id}: more requests than golden replies`);
  }
  return errors;
}

export function checkScenarioExpectation(
  scenario: OfflineScenario,
  result: ScenarioResult,
  requests: ScenarioRequestMetric[],
): string[] {
  const errors: string[] = [];
  const expected = scenario.expected;
  if (result.ok !== expected.ok)
    errors.push(`${scenario.id}: ok=${result.ok}, expected ${expected.ok}`);
  if (result.modelCalls !== expected.modelCalls)
    errors.push(`${scenario.id}: modelCalls=${result.modelCalls}, expected ${expected.modelCalls}`);
  if (result.attempts !== expected.attempts)
    errors.push(`${scenario.id}: attempts=${result.attempts}, expected ${expected.attempts}`);
  if (expected.verify === null) {
    if (result.verify) errors.push(`${scenario.id}: expected no verify summary`);
  } else if (!result.verify) {
    errors.push(`${scenario.id}: expected verify summary`);
  } else {
    if (result.verify.ok !== expected.verify.ok)
      errors.push(`${scenario.id}: verify.ok=${result.verify.ok}, expected ${expected.verify.ok}`);
    if (result.verify.applied !== expected.verify.applied)
      errors.push(
        `${scenario.id}: verify.applied=${result.verify.applied}, expected ${expected.verify.applied}`,
      );
    if (
      JSON.stringify(result.verify.changedFiles) !== JSON.stringify(expected.verify.changedFiles)
    ) {
      errors.push(
        `${scenario.id}: changedFiles=${JSON.stringify(result.verify.changedFiles)}, expected ${JSON.stringify(expected.verify.changedFiles)}`,
      );
    }
  }
  if (expected.answerContains && !(result.answer ?? '').includes(expected.answerContains)) {
    errors.push(`${scenario.id}: answer missing ${JSON.stringify(expected.answerContains)}`);
  }
  if (scenario.mode === 'answer' && result.verify)
    errors.push(`${scenario.id}: answer mode has verify`);
  const retries = requests.slice(1);
  if (scenario.expectFeedbackOnRetry && !retries.some((r) => r.containsFeedback)) {
    errors.push(`${scenario.id}: no verify-feedback retry request observed`);
  }
  if (scenario.expectRepairOnRetry && !retries.some((r) => r.containsRepair)) {
    errors.push(`${scenario.id}: no parse/validation-repair request observed`);
  }
  // Fake usage sums must equal the runner's reported tokens.
  const usage = sumUsage(scenario.replies);
  if (JSON.stringify(result.tokens) !== JSON.stringify(usage)) {
    errors.push(
      `${scenario.id}: runner tokens ${JSON.stringify(result.tokens)} != fake usage ${JSON.stringify(usage)}`,
    );
  }
  return errors;
}

export interface OfflineDiff {
  behaviorDiffs: string[];
  promptDiffs: string[];
}

/**
 * Compare fresh vs committed offline results. Behavioral expectations and
 * fake-usage token totals must match exactly. Prompt hash/size drift is
 * reported separately so a prompt-only change (worker 173) is visible without
 * failing until explicitly re-baselined with `--update`.
 */
export function diffOfflineResults(
  committed: OfflineBenchResult,
  fresh: OfflineBenchResult,
): OfflineDiff {
  const behaviorDiffs: string[] = [];
  const promptDiffs: string[] = [];
  if (committed.scenarios.length !== fresh.scenarios.length)
    behaviorDiffs.push(`scenario count ${fresh.scenarios.length} != ${committed.scenarios.length}`);
  for (const freshScenario of fresh.scenarios) {
    const old = committed.scenarios.find((s) => s.id === freshScenario.id);
    if (!old) {
      behaviorDiffs.push(`${freshScenario.id}: missing in committed results`);
      continue;
    }
    const behaviorA = JSON.stringify({
      result: old.result,
      usage: old.scenario,
      expected: old.expected,
      requestFlags: old.requests.map((r) => ({
        containsFeedback: r.containsFeedback,
        containsRepair: r.containsRepair,
      })),
    });
    const behaviorB = JSON.stringify({
      result: freshScenario.result,
      usage: freshScenario.scenario,
      expected: freshScenario.expected,
      requestFlags: freshScenario.requests.map((r) => ({
        containsFeedback: r.containsFeedback,
        containsRepair: r.containsRepair,
      })),
    });
    if (behaviorA !== behaviorB) {
      behaviorDiffs.push(
        `${freshScenario.id}: behavior changed — committed ${behaviorA.slice(0, 180)} vs fresh ${behaviorB.slice(0, 180)}`,
      );
    }
    const promptA = JSON.stringify({
      promptHash: old.promptHash,
      promptTokensO200k: old.promptTokensO200k,
      requests: old.requests.map((r) => ({
        promptHash: r.promptHash,
        systemTokens: r.systemTokens,
        userTokens: r.userTokens,
      })),
    });
    const promptB = JSON.stringify({
      promptHash: freshScenario.promptHash,
      promptTokensO200k: freshScenario.promptTokensO200k,
      requests: freshScenario.requests.map((r) => ({
        promptHash: r.promptHash,
        systemTokens: r.systemTokens,
        userTokens: r.userTokens,
      })),
    });
    if (promptA !== promptB) {
      const deltaPct =
        old.promptTokensO200k === 0
          ? 0
          : Math.round(
              ((freshScenario.promptTokensO200k - old.promptTokensO200k) / old.promptTokensO200k) *
                10000,
            ) / 100;
      promptDiffs.push(
        `${freshScenario.id}: prompt ${old.promptTokensO200k} -> ${freshScenario.promptTokensO200k} o200k tokens (${deltaPct >= 0 ? '+' : ''}${deltaPct}%), hash ${old.promptHash.slice(0, 12)} -> ${freshScenario.promptHash.slice(0, 12)}`,
      );
    }
  }
  return { behaviorDiffs, promptDiffs };
}

export function validateOfflineThresholds(
  fresh: OfflineBenchResult,
  committed: OfflineBenchResult | null,
  thresholds: OfflineThresholds,
): string[] {
  const errors: string[] = [];
  if (thresholds.schema !== OFFLINE_THRESHOLDS_SCHEMA)
    errors.push(`unexpected thresholds schema ${String(thresholds.schema)}`);
  if (!committed) return errors;
  for (const scenario of fresh.scenarios) {
    const old = committed.scenarios.find((s) => s.id === scenario.id);
    if (!old || old.promptTokensO200k === 0) continue;
    const growthPct =
      ((scenario.promptTokensO200k - old.promptTokensO200k) / old.promptTokensO200k) * 100;
    if (growthPct > thresholds.maxPromptTokenGrowthPct) {
      errors.push(
        `${scenario.id}: prompt grew ${growthPct.toFixed(2)}% > ${thresholds.maxPromptTokenGrowthPct}%`,
      );
    }
  }
  return errors;
}

export function summarizeOffline(
  scenarios: OfflineScenarioResult[],
): OfflineBenchResult['summary'] {
  const fakeUsageTotals = { prompt: 0, completion: 0, reasoning: 0, total: 0 };
  for (const scenario of scenarios) {
    fakeUsageTotals.prompt += scenario.result.tokens.prompt;
    fakeUsageTotals.completion += scenario.result.tokens.completion;
    fakeUsageTotals.reasoning += scenario.result.tokens.reasoning;
    fakeUsageTotals.total += scenario.result.tokens.total;
  }
  return {
    scenarioCount: scenarios.length,
    totalModelCalls: scenarios.reduce((s, sc) => s + sc.result.modelCalls, 0),
    totalAttempts: scenarios.reduce((s, sc) => s + sc.result.attempts, 0),
    totalPromptTokensO200k: scenarios.reduce((s, sc) => s + sc.promptTokensO200k, 0),
    fakeUsageTotals,
  };
}

export function renderOfflineMarkdown(result: OfflineBenchResult): string {
  const lines: string[] = [];
  lines.push(`# One-shot runner — offline deterministic scenarios (${result.measuredAt})`);
  lines.push('');
  lines.push(
    `Model is mocked (\`${result.model}\`); provider usage numbers are fixed golden values. Prompt tokens are exact \`${result.tokenizer}\` on normalized prompts.`,
  );
  lines.push('');
  lines.push(
    '| Scenario | Mode | Ok | Calls | Attempts | Verify | Prompt o200k | Fake prompt | Fake completion | Fake reasoning | Fake total |',
  );
  lines.push('| --- | --- | --- | ---: | ---: | --- | ---: | ---: | ---: | ---: | ---: |');
  for (const s of result.scenarios) {
    const verify = s.result.verify
      ? `${s.result.verify.ok ? 'ok' : 'fail'}${s.result.verify.applied ? ', applied' : ''} (${s.result.verify.changedFiles.length} file${s.result.verify.changedFiles.length === 1 ? '' : 's'})`
      : s.mode === 'answer'
        ? 'n/a (answer)'
        : '—';
    lines.push(
      `| \`${s.id}\` | ${s.mode} | ${s.result.ok ? 'yes' : 'no'} | ${s.result.modelCalls} | ${s.result.attempts} | ${verify} | ${s.promptTokensO200k} | ${s.result.tokens.prompt} | ${s.result.tokens.completion} | ${s.result.tokens.reasoning} | ${s.result.tokens.total} |`,
    );
  }
  lines.push('');
  const sum = result.summary;
  lines.push(
    `Totals: ${sum.scenarioCount} scenarios, ${sum.totalModelCalls} model calls, ${sum.totalAttempts} verify attempts, ${sum.totalPromptTokensO200k} prompt o200k tokens; fake usage prompt ${sum.fakeUsageTotals.prompt} / completion ${sum.fakeUsageTotals.completion} / reasoning ${sum.fakeUsageTotals.reasoning} / total ${sum.fakeUsageTotals.total}.`,
  );
  return lines.join('\n');
}
