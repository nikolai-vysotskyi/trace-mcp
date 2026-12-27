import fs from 'node:fs';
import path from 'node:path';
import { describe, expect, it } from 'vitest';

/**
 * docs/_data/nokia_effort_matrix.json feeds the public effort comparison.
 * benchmarks/nokia-effort/manifest.json is the run ledger; every published
 * figure must come from it, and every published demo must stay self-contained.
 */

const ROOT = path.resolve(__dirname, '../..');
const DEMOS = path.join(ROOT, 'docs/demos/nokia-effort');
const IMAGES = path.join(ROOT, 'docs/images/effort');
const json = (p: string) => JSON.parse(fs.readFileSync(path.join(ROOT, p), 'utf8'));

interface Published {
  model: string;
  label: string;
  effort: string;
  arm: string;
  output_tokens: number;
  prefill_tokens: number;
  cost_usd: number | null;
  seconds: number;
  status: 'ok' | 'failed';
  demo: string | null;
  image: string | null;
  failure?: string;
}
interface Ledger {
  model: string;
  effort: string;
  arm: string;
  output_tokens: number;
  total_input_tokens: number;
  cached_input_tokens: number;
  cost_usd: number | null;
  seconds: number;
  passed: boolean;
}

const runs: Published[] = json('docs/_data/nokia_effort_matrix.json').runs;
const manifest = json('benchmarks/nokia-effort/manifest.json');
const ledger: Ledger[] = manifest.runs;
const key = (r: { model: string; effort: string; arm: string }) =>
  `${r.model}_${r.effort}_${r.arm}`;

describe('nokia effort matrix', () => {
  it('publishes every manifest run with its exact figures, failures included', () => {
    expect(new Set(runs.map(key)).size).toBe(runs.length);
    expect(runs.map(({ label, failure, ...r }) => r)).toEqual(
      ledger.map((r) => ({
        model: r.model,
        effort: r.effort,
        arm: r.arm,
        output_tokens: r.output_tokens,
        prefill_tokens: r.total_input_tokens,
        cost_usd: r.cost_usd,
        seconds: r.seconds,
        status: r.passed ? 'ok' : 'failed',
        demo: r.passed ? `/demos/nokia-effort/${key(r)}/` : null,
        image: r.passed ? `/images/effort/${key(r)}.webp` : null,
      })),
    );
    expect(runs.filter((r) => r.status === 'failed').map(key)).toEqual([
      'gpt-6-luna_low_without',
      'gpt-6-luna_medium_with',
      'qwen4_xhigh_with',
    ]);
    expect(runs).toHaveLength(42);
    expect(runs.filter((r) => r.failure).map(key)).toEqual(['qwen4_xhigh_with']);
    expect([...new Set(runs.filter((r) => r.model === 'qwen4').map((r) => r.effort))]).toEqual([
      'low',
      'high',
      'xhigh',
    ]);
  });

  it('prices Codex runs at the published rates and leaves the local model unpriced', () => {
    const pairs = json('docs/_data/nokia_model_pairs.json');
    for (const [model, pair] of [
      ['gpt-6-luna', 'luna'],
      ['gpt-6.2-sol', 'sol'],
      ['gpt-6.3-astra', 'astra'],
    ]) {
      const rate = pairs[pair].apiPricePerMillion;
      const own = ledger.filter((r) => r.model === model);
      expect(own).toHaveLength(6);
      for (const r of own) {
        const usd =
          ((r.total_input_tokens - r.cached_input_tokens) * rate.uncachedInput +
            r.cached_input_tokens * rate.cachedInput +
            r.output_tokens * rate.output) /
          1e6;
        expect(r.cost_usd, key(r)).toBeCloseTo(usd, 5);
      }
    }
    for (const r of runs) expect(r.cost_usd === null, key(r)).toBe(r.model === 'qwen4');
  });

  it('ships exactly one demo and one image per successful run', () => {
    const ok = runs
      .filter((r) => r.status === 'ok')
      .map(key)
      .sort();
    expect(fs.readdirSync(DEMOS).sort()).toEqual(ok);
    expect(fs.readdirSync(IMAGES).sort()).toEqual(ok.map((k) => `${k}.webp`).sort());
    for (const k of ok) expect(fs.existsSync(path.join(DEMOS, k, 'index.html')), k).toBe(true);
  });

  it('keeps demos off the network and out of the site origin state', () => {
    const forbidden =
      /localStorage|sessionStorage|indexedDB|document\.cookie|cookieStore|\bcaches\b|navigator\.(?!vibrate)\w+|\bfetch\s*\(|XMLHttpRequest|WebSocket|EventSource|importScripts|Worker\s*\(|RTCPeer|\bimport\s*\(|\beval\s*\(|new Function|postMessage|BroadcastChannel|window\.(?:open|parent|top|opener)\b|\blocation\b|\bhistory\.|<iframe|<base\b/;
    const files = fs
      .readdirSync(DEMOS, { recursive: true, withFileTypes: true })
      .filter((f) => f.isFile())
      .map((f) => path.join(f.parentPath, f.name));
    expect(files.length).toBeGreaterThan(38);
    for (const file of files) {
      const rel = path.relative(DEMOS, file);
      expect(rel).toMatch(/\.(html|js|css|svg)$/);
      const src = fs.readFileSync(file, 'utf8');
      expect(src.match(forbidden)?.[0], rel).toBeUndefined();
      const external = src
        .replace(/http:\/\/www\.w3\.org\/\d{4}\/\w+/g, '')
        .match(/(?:https?:|["'(=])\/\/[a-z0-9.-]+\.[a-z]{2,}/i);
      expect(external?.[0], rel).toBeUndefined();
    }
  });
});
