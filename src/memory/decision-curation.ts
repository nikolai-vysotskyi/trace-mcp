/**
 * Decision curation — deterministic quality layer over the decision store.
 *
 * Complements `decision-quality.ts` (the insert-time mined-fragment gate) and
 * `decision-consolidator.ts` (LLM-assisted consolidation). Everything here is
 * deterministic, synchronous and schema-free so it can run:
 *
 *   - on read paths (`queryDecisions({ curate: true })`, `wake-up`,
 *     `enrichment`) to prefer signal over noise;
 *   - as maintenance (`DecisionStore.mergeNearDuplicateDecisions`,
 *     `findContradictions`, `findStaleDecisions`);
 *   - as a prompt formatter (`buildDecisionPromptContext`) for compact,
 *     token-efficient context injection.
 *
 * Capabilities:
 *   1. Near-duplicate detection + safe canonical selection + content merge.
 *   2. Contradiction detection (negation / opposing choice / anchor conflict).
 *   3. Staleness assessment (expired / low confidence / low-quality mined /
 *      stale code link / superseded by a higher-quality contradiction).
 *   4. Confidence + freshness + relevance ranking (composite quality score).
 *   5. Capping/noise reduction and concise prompt-friendly formatting.
 *
 * Leaf-ish module: imports only `decision-types.ts` leaf types,
 * `decision-quality.ts` and `decision-link-validation.ts`. No store import.
 */

import type { DecisionRow } from './decision-types.js';
import { validateDecisionCodeLink, type CodeLinkValidation } from './decision-link-validation.js';
import { minedDecisionRejectReason } from './decision-quality.js';

// ════════════════════════════════════════════════════════════════════════
// TOKENISATION / TEXT NORMALISATION
// ════════════════════════════════════════════════════════════════════════

/** Common English function words + decision-recording boilerplate. Excluded
 *  from similarity/choice matching so "Use X for Y" and "Adopt X for Y" compare
 *  on the actual subject matter. */
const STOPWORDS = new Set([
  'a',
  'an',
  'the',
  'and',
  'or',
  'but',
  'nor',
  'so',
  'yet',
  'for',
  'to',
  'in',
  'on',
  'at',
  'by',
  'from',
  'of',
  'with',
  'without',
  'into',
  'onto',
  'over',
  'under',
  'about',
  'as',
  'per',
  'via',
  'than',
  'then',
  'that',
  'this',
  'these',
  'those',
  'it',
  'its',
  "it's",
  'they',
  'them',
  'their',
  'we',
  'us',
  'our',
  'you',
  'your',
  'i',
  'me',
  'my',
  'mine',
  'is',
  'are',
  'was',
  'were',
  'be',
  'been',
  'being',
  'have',
  'has',
  'had',
  'do',
  'does',
  'did',
  'will',
  'would',
  'shall',
  'should',
  'can',
  'could',
  'may',
  'might',
  'must',
  'not',
  'no',
  'never',
  "don't",
  'dont',
  'if',
  'when',
  'where',
  'while',
  'because',
  'since',
  'which',
  'who',
  'what',
  'how',
  'why',
  'all',
  'any',
  'each',
  'every',
  'some',
  'more',
  'most',
  'other',
  'another',
  'same',
  'just',
  'also',
  'now',
  'still',
  'already',
  'only',
  'very',
  'too',
  'here',
  'there',
  'please',
  'going',
  'went',
  'well',
  'instead',
  'rather',
  'using',
  'used',
]);

/** Leading decision verbs stripped from subject phrases before comparison. */
const DECISION_META = new Set([
  'use',
  'uses',
  'using',
  'used',
  'adopt',
  'adopts',
  'adopted',
  'adopting',
  'choose',
  'chooses',
  'chose',
  'chosen',
  'choosing',
  'pick',
  'picks',
  'picked',
  'picking',
  'prefer',
  'prefers',
  'preferred',
  'preferring',
  'go',
  'goes',
  'going',
  'went',
  'switch',
  'switches',
  'switched',
  'switching',
  'switch to',
  'migrate',
  'migrates',
  'migrated',
  'migrating',
  'move',
  'moves',
  'moved',
  'moving',
  'transition',
  'transitioned',
  'port',
  'ported',
  'convert',
  'converted',
  'replace',
  'replaces',
  'replaced',
  'replacing',
  'swap',
  'swapped',
  'standardise',
  'standardize',
  'standardised',
  'standardized',
  'opt',
  'opts',
  'opted',
  'opting',
  'favor',
  'favour',
  'favored',
  'favoured',
  'select',
  'selects',
  'selected',
  'keep',
  'keeps',
  'kept',
  'keeping',
  'introduce',
  'introduced',
  'add',
  'added',
  'implement',
  'implemented',
  'enable',
  'enabled',
  'disable',
  'disabled',
  'set',
  'pin',
  'pinned',
  'store',
  'stored',
  'serve',
  'served',
  'run',
  'runs',
  'build',
  'built',
  'write',
  'writes',
  'emit',
  'emits',
  'make',
  'made',
  'apply',
  'applied',
  'stick',
  'stuck',
  'continue',
  'continued',
  'drop',
  'drops',
  'dropped',
  'remove',
  'removes',
  'removed',
  'avoid',
  'avoids',
  'avoided',
  'reject',
  'rejected',
  'deprecate',
  'deprecated',
  'retire',
  'retired',
  'stop',
  'stopped',
  'decision',
  'decisions',
  'decided',
]);

/** Generic context words that should not by themselves make two decisions
 *  "about the same subject" (otherwise "auth service" vs "billing service"
 *  conflicts on "service"). */
const GENERIC_CONTEXT_WORDS = new Set([
  'service',
  'services',
  'app',
  'apps',
  'application',
  'applications',
  'system',
  'systems',
  'support',
  'supports',
  'code',
  'project',
  'projects',
  'module',
  'modules',
  'feature',
  'features',
  'layer',
  'layers',
  'path',
  'paths',
  'flow',
  'flows',
  'logic',
  'work',
  'thing',
  'things',
  'stuff',
  'part',
  'parts',
  'case',
  'cases',
  'way',
  'ways',
  'time',
  'times',
  'new',
  'old',
  'line',
  'lines',
  'make',
  'making',
  'use',
  'using',
  'used',
]);

/** Lowercase, strip non-alphanumerics to spaces, collapse whitespace. */
export function normalizeDecisionText(s: string): string {
  return (s ?? '')
    .toLowerCase()
    .replace(/[^a-z0-9]+/g, ' ')
    .trim();
}

function rawTokens(s: string): string[] {
  const m = (s ?? '').toLowerCase().match(/[a-z0-9]+/g);
  return m ?? [];
}

/** Lightweight English stemmer — enough to match common inflections
 *  (hash/hashing, migrate/migrating/migration) without a dependency. */
export function stemDecisionToken(word: string): string {
  let w = word.toLowerCase();
  if (w.length <= 3) return w;
  if (w.endsWith('ies') && w.length > 4) return `${w.slice(0, -3)}y`;
  if (w.endsWith('ing') && w.length > 5) {
    w = w.slice(0, -3);
  } else if (w.endsWith('ed') && w.length > 4) {
    w = w.slice(0, -2);
  } else if (w.endsWith('es') && w.length > 4 && /(s|x|z|ch|sh)$/.test(w.slice(0, -2))) {
    w = w.slice(0, -2);
  } else if (w.endsWith('s') && !w.endsWith('ss') && w.length > 3) {
    w = w.slice(0, -1);
  }
  if (w.endsWith('ion') && w.length > 5) w = w.slice(0, -3);
  if (w.endsWith('e') && w.length > 3) w = w.slice(0, -1);
  return w;
}

/** Subject-matter tokens: raw tokens minus stopwords / decision meta,
 *  stemmed, deduped, preserving order. */
export function decisionSubjectTokens(text: string): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const token of rawTokens(text)) {
    if (token.length < 2) continue;
    if (STOPWORDS.has(token) || DECISION_META.has(token)) continue;
    const stem = stemDecisionToken(token);
    if (!stem || seen.has(stem)) continue;
    seen.add(stem);
    out.push(stem);
  }
  return out;
}

function numericTokens(text: string): Set<string> {
  const out = new Set<string>();
  for (const m of (text ?? '').matchAll(/\d+/g)) out.add(m[0]);
  return out;
}

function sameNumericTokens(a: string, b: string): boolean {
  const na = numericTokens(a);
  const nb = numericTokens(b);
  if (na.size === 0 && nb.size === 0) return true;
  if (na.size !== nb.size) return false;
  for (const n of na) if (!nb.has(n)) return false;
  return true;
}

function charTrigrams(s: string): Set<string> {
  const out = new Set<string>();
  const norm = normalizeDecisionText(s);
  if (norm.length < 3) {
    if (norm.length > 0) out.add(norm);
    return out;
  }
  for (let i = 0; i <= norm.length - 3; i++) out.add(norm.slice(i, i + 3));
  return out;
}

function trigramJaccard(a: Set<string>, b: Set<string>): number {
  if (a.size === 0 && b.size === 0) return 0;
  if (a.size === 0 || b.size === 0) return 0;
  let inter = 0;
  for (const t of a) if (b.has(t)) inter++;
  const union = a.size + b.size - inter;
  return union === 0 ? 0 : inter / union;
}

function intersectionSize(a: string[], b: string[]): number {
  const sb = new Set(b);
  let n = 0;
  for (const x of a) if (sb.has(x)) n++;
  return n;
}

function intersectionValues(a: string[], b: string[]): string[] {
  const sb = new Set(b);
  return [...new Set(a.filter((x) => sb.has(x)))];
}

// ════════════════════════════════════════════════════════════════════════
// 1. NEAR-DUPLICATE DETECTION
// ════════════════════════════════════════════════════════════════════════

export type DuplicateReason = 'exact_title' | 'near_title' | 'near_content';

export interface DecisionSimilarity {
  title_similarity: number;
  content_similarity: number;
  score: number;
  reason?: DuplicateReason;
}

export interface SimilarityOptions {
  /** Below this combined score a pair is not a near-duplicate. Default 0.8. */
  minSimilarity?: number;
}

export interface NearDuplicateGroup {
  keepId: number;
  duplicateIds: number[];
  memberIds: number[];
  similarity: number;
  reason: DuplicateReason;
  keep: DecisionRow;
  duplicates: DecisionRow[];
}

export interface NearDuplicateOptions extends SimilarityOptions {
  requireSameType?: boolean;
  requireSameProject?: boolean;
  activeOnly?: boolean;
  /** Hard cap on rows considered (protects O(n^2) on giant stores). Default 2000. */
  maxRows?: number;
}

function titleMatchInfo(a: string, b: string): { score: number; reason?: DuplicateReason } {
  const na = normalizeDecisionText(a);
  const nb = normalizeDecisionText(b);
  if (!na || !nb) return { score: 0 };
  if (na === nb) return { score: 1, reason: 'exact_title' };
  // Different numeric parameters ("Node 20" vs "Node 22", "UUIDv7" vs
  // "UUIDv4", "Decision 0" vs "Decision 1") are materially different choices.
  if (!sameNumericTokens(a, b)) return { score: 0 };

  const ta = decisionSubjectTokens(a);
  const tb = decisionSubjectTokens(b);
  if (ta.length === 0 || tb.length === 0) return { score: 0 };

  const inter = intersectionSize(ta, tb);
  if (inter === 0) return { score: 0 };
  const union = ta.length + tb.length - inter;
  const jaccard = inter / union;
  const minLen = Math.min(ta.length, tb.length);
  const containment = inter / minLen;
  const charSim = trigramJaccard(charTrigrams(na), charTrigrams(nb));

  let score = Math.max(jaccard, charSim * 0.92);
  if (containment >= 0.9 && minLen >= 2) {
    score = Math.max(score, 0.9 + 0.09 * containment);
  } else if (containment === 1 && minLen === 1) {
    // Single-token subset ("Use PostgreSQL" vs "Use PostgreSQL (new)") needs
    // supporting content overlap to qualify — see decisionPairSimilarity.
    score = Math.max(score, 0.6);
  }
  if (score >= 0.8) return { score, reason: 'near_title' };
  return { score };
}

function contentTokenSimilarity(a: string, b: string): number {
  const ta = decisionSubjectTokens(a);
  const tb = decisionSubjectTokens(b);
  if (ta.length === 0 || tb.length === 0) return 0;
  const inter = intersectionSize(ta, tb);
  if (inter === 0) return 0;
  const union = ta.length + tb.length - inter;
  const jaccard = inter / union;
  const minLen = Math.min(ta.length, tb.length);
  const containment = inter / minLen;
  // Content windows often mirror each other with a sentence added/removed.
  return Math.max(jaccard, containment >= 0.85 ? containment * 0.9 : 0);
}

/** Pairwise similarity between two decisions (title + content). */
export function decisionPairSimilarity(a: DecisionRow, b: DecisionRow): DecisionSimilarity {
  const title = titleMatchInfo(a.title ?? '', b.title ?? '');
  const content = contentTokenSimilarity(a.content ?? '', b.content ?? '');
  let score = title.score;
  let reason = title.reason;

  // Near-identical content with a related (not identical) title.
  if (content >= 0.7 && title.score >= 0.4) {
    const combined = 0.75 + 0.2 * content;
    if (combined > score) {
      score = combined;
      reason = 'near_content';
    }
  }
  return {
    title_similarity: title.score,
    content_similarity: content,
    score,
    ...(reason ? { reason } : {}),
  };
}

function anchorsCompatibleForDuplicate(a: DecisionRow, b: DecisionRow): boolean {
  if (a.symbol_id && b.symbol_id && a.symbol_id !== b.symbol_id) return false;
  if (!a.symbol_id && !b.symbol_id && a.file_path && b.file_path && a.file_path !== b.file_path) {
    return false;
  }
  return true;
}

/** Canonical duplicate winner: hand-authored > approved > auto > mined, then
 *  confidence, content richness, recall hits, freshest write, newest id. */
export function chooseCanonicalDecision(rows: DecisionRow[]): DecisionRow {
  const ranked = [...rows].sort((a, b) => {
    const pa = provenanceRank(a);
    const pb = provenanceRank(b);
    if (pa !== pb) return pb - pa;
    const ca = effectiveConfidence(a);
    const cb = effectiveConfidence(b);
    if (ca !== cb) return cb - ca;
    const la = Math.min((a.content ?? '').length, 4000);
    const lb = Math.min((b.content ?? '').length, 4000);
    if (la !== lb) return lb - la;
    const ha = a.hit_count ?? 0;
    const hb = b.hit_count ?? 0;
    if (ha !== hb) return hb - ha;
    const ua = rowUpdatedMs(a);
    const ub = rowUpdatedMs(b);
    if (ua !== ub) return ub - ua;
    return (b.id ?? 0) - (a.id ?? 0);
  });
  return ranked[0];
}

/**
 * Find groups of near-duplicate active decisions.
 *
 * Groups never cross project_root or type boundaries, never merge rows with
 * conflicting anchors, and never merge a contradiction pair (those are
 * surfaced by `findContradictionPairs` instead).
 */
export function findNearDuplicateGroups(
  rows: DecisionRow[],
  opts: NearDuplicateOptions = {},
): NearDuplicateGroup[] {
  const minSim = clamp01(opts.minSimilarity ?? 0.8);
  const requireSameType = opts.requireSameType !== false;
  const requireSameProject = opts.requireSameProject !== false;
  const activeOnly = opts.activeOnly !== false;
  const maxRows = Math.max(2, Math.min(opts.maxRows ?? 2000, 5000));

  const pool = rows.filter((r) => !activeOnly || r.valid_until == null).slice(0, maxRows);
  const n = pool.length;
  if (n < 2) return [];

  const parent = Array.from({ length: n }, (_, i) => i);
  const find = (x: number): number => {
    let r = x;
    while (parent[r] !== r) r = parent[r];
    let c = x;
    while (parent[c] !== c) {
      const next = parent[c];
      parent[c] = r;
      c = next;
    }
    return r;
  };
  const union = (a: number, b: number): void => {
    const ra = find(a);
    const rb = find(b);
    if (ra !== rb) parent[rb] = ra;
  };

  let pairBest = 0;
  for (let i = 0; i < n; i++) {
    for (let j = i + 1; j < n; j++) {
      const a = pool[i];
      const b = pool[j];
      if (requireSameProject && a.project_root !== b.project_root) continue;
      if (requireSameType && a.type !== b.type) continue;
      if (!anchorsCompatibleForDuplicate(a, b)) continue;
      if (detectContradiction(a, b)) continue;
      const sim = decisionPairSimilarity(a, b);
      if (sim.score >= minSim) {
        union(i, j);
        pairBest = Math.max(pairBest, sim.score);
      }
    }
  }

  const components = new Map<number, number[]>();
  for (let i = 0; i < n; i++) {
    const r = find(i);
    const arr = components.get(r) ?? [];
    arr.push(i);
    components.set(r, arr);
  }

  const groups: NearDuplicateGroup[] = [];
  for (const indices of components.values()) {
    if (indices.length < 2) continue;
    const members = indices.map((i) => pool[i]);
    const keep = chooseCanonicalDecision(members);
    // Union-find is edge-based: A~B and B~C can put A and C in one component
    // even when A/C contradict or carry incompatible anchors. Only keep
    // duplicates that are themselves compatible with the canonical row.
    const duplicates = members.filter(
      (m) =>
        m.id !== keep.id && anchorsCompatibleForDuplicate(keep, m) && !detectContradiction(keep, m),
    );
    if (duplicates.length === 0) continue;
    const groupMembers = [keep, ...duplicates];
    let bestSim = 0;
    let bestReason: DuplicateReason = 'near_title';
    for (let i = 0; i < groupMembers.length; i++) {
      for (let j = i + 1; j < groupMembers.length; j++) {
        const sim = decisionPairSimilarity(groupMembers[i], groupMembers[j]);
        if (sim.score > bestSim) {
          bestSim = sim.score;
          bestReason = sim.reason ?? 'near_title';
        }
      }
    }
    groups.push({
      keepId: keep.id,
      duplicateIds: duplicates.map((d) => d.id).sort((a, b) => a - b),
      memberIds: groupMembers.map((m) => m.id).sort((a, b) => a - b),
      similarity: Number((bestSim || pairBest).toFixed(4)),
      reason: bestReason,
      keep,
      duplicates,
    });
  }
  groups.sort((a, b) => a.keepId - b.keepId);
  return groups;
}

// ════════════════════════════════════════════════════════════════════════
// 2. CONTENT / TAG MERGE
// ════════════════════════════════════════════════════════════════════════

function splitSentences(text: string): string[] {
  const trimmed = (text ?? '').trim();
  if (!trimmed) return [];
  const parts = trimmed
    .split(/\n+/)
    .flatMap((line) => line.split(/(?<=[.!?])\s+/))
    .map((s) => s.trim())
    .filter((s) => s.length > 0);
  return parts;
}

function sentenceKey(s: string): string {
  return normalizeDecisionText(s);
}

/**
 * Merge two decision contents without duplicating near-identical sentences.
 * Keeps the canonical text first, appends only novel sentences from the
 * duplicate, and caps the result to `maxChars` (default 4000) at a word
 * boundary so merged rows stay prompt-friendly.
 */
export function mergeDecisionContents(
  canonicalContent: string,
  duplicateContent: string,
  maxChars = 4000,
): string {
  const a = (canonicalContent ?? '').trim();
  const b = (duplicateContent ?? '').trim();
  if (!a) return capText(b, maxChars);
  if (!b) return capText(a, maxChars);
  const na = normalizeDecisionText(a);
  const nb = normalizeDecisionText(b);
  if (!nb || na.includes(nb)) return capText(a, maxChars);
  if (na && nb.includes(na) && b.length > a.length) return capText(b, maxChars);

  const seen = new Set<string>();
  const ordered: string[] = [];
  for (const sentence of splitSentences(a)) {
    const key = sentenceKey(sentence);
    if (!key || seen.has(key)) continue;
    seen.add(key);
    ordered.push(sentence);
  }
  for (const sentence of splitSentences(b)) {
    const key = sentenceKey(sentence);
    if (!key || seen.has(key)) continue;
    // Skip a sentence already covered by the accumulated text (substring).
    if (key.length >= 12 && normalizeDecisionText(ordered.join(' ')).includes(key)) continue;
    seen.add(key);
    ordered.push(sentence);
  }
  return capText(ordered.join(' '), maxChars);
}

/** Union tags (case-preserving, order-preserving, capped at 20). */
export function mergeDecisionTags(
  a: string[] | null | undefined,
  b: string[] | null | undefined,
): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const tag of [...(a ?? []), ...(b ?? [])]) {
    if (typeof tag !== 'string') continue;
    const t = tag.trim();
    if (!t) continue;
    const key = t.toLowerCase();
    if (seen.has(key)) continue;
    seen.add(key);
    out.push(t);
    if (out.length >= 20) break;
  }
  return out;
}

export function parseDecisionTags(raw: string | null | undefined): string[] {
  if (!raw) return [];
  try {
    const parsed = JSON.parse(raw);
    if (!Array.isArray(parsed)) return [];
    return parsed.filter((t): t is string => typeof t === 'string').slice(0, 20);
  } catch {
    return [];
  }
}

// ════════════════════════════════════════════════════════════════════════
// 3. CONTRADICTION DETECTION
// ════════════════════════════════════════════════════════════════════════

export interface ChoiceClaim {
  chosen: string[];
  rejected: string[];
  context: string[];
  negated: boolean;
  is_claim: boolean;
}

const CONFLICT_TYPES = new Set([
  'tech_choice',
  'architecture_decision',
  'convention',
  'preference',
  'tradeoff',
]);

function phraseTokens(phrase: string, stripGeneric = false): string[] {
  const out: string[] = [];
  const seen = new Set<string>();
  for (const token of rawTokens(phrase)) {
    if (token.length < 2) continue;
    if (STOPWORDS.has(token) || DECISION_META.has(token)) continue;
    if (stripGeneric && GENERIC_CONTEXT_WORDS.has(token)) continue;
    const stem = stemDecisionToken(token);
    if (!stem || seen.has(stem)) continue;
    seen.add(stem);
    out.push(stem);
  }
  return out;
}

function contextTokens(title: string, chosen: string[], rejected: string[]): string[] {
  const exclude = new Set([...chosen, ...rejected]);
  const out: string[] = [];
  const seen = new Set<string>();
  for (const token of rawTokens(title)) {
    if (token.length < 2) continue;
    if (STOPWORDS.has(token) || DECISION_META.has(token)) continue;
    if (GENERIC_CONTEXT_WORDS.has(token)) continue;
    const stem = stemDecisionToken(token);
    if (!stem || exclude.has(stem) || seen.has(stem)) continue;
    seen.add(stem);
    out.push(stem);
  }
  return out;
}

function stripLeadingVerb(phrase: string): { text: string; negated: boolean } {
  let text = phrase.trim();
  let negated = false;
  if (
    /^(?:we\s+)?(?:should\s+)?(?:do not|don't|never|avoid|stop using|stop|no longer)\s+/i.test(text)
  ) {
    negated = true;
    text = text.replace(
      /^(?:we\s+)?(?:should\s+)?(?:do not|don't|never|avoid|stop using|stop|no longer)\s+/i,
      '',
    );
  }
  text = text.replace(
    /^(?:we\s+)?(?:should\s+)?(?:use|using|adopt|choose|chose|chosen|pick|prefer|go with|going with|standardize on|standardise on|opt for|favor|favour|select|keep|introduce|add|implement|enable|disable|set|pin|store|serve|run|build|write|emit|make|apply|fall back to|default to|stick with|continue with|switch|migrate|move|transition|port|convert)\s+/i,
    '',
  );
  return { text, negated };
}

function splitChoiceAndContext(phrase: string): { choice: string; remainder: string } {
  const m = phrase.match(/^(.+?)(?:\s+(?:for|to|in|on|across|within|until)\s+(.+))?$/i);
  if (!m) return { choice: phrase.trim(), remainder: '' };
  return { choice: (m[1] ?? phrase).trim(), remainder: (m[2] ?? '').trim() };
}

/**
 * Extract the decision's chosen/rejected technology + subject context from a
 * title. Deterministic and deliberately conservative: titles without an
 * explicit choice verb return `is_claim=false`.
 */
export function parseChoiceClaim(title: string): ChoiceClaim {
  const raw = (title ?? '').trim().replace(/\s+/g, ' ');
  const empty: ChoiceClaim = {
    chosen: [],
    rejected: [],
    context: [],
    negated: false,
    is_claim: false,
  };
  if (!raw) return empty;
  const lower = raw.toLowerCase();

  let chosenPhrase = '';
  let rejectedPhrase = '';
  let negated = false;
  let matched = false;

  // Switch/migrate from X to Y
  let m = lower.match(
    /^(?:.*?\b)?(?:switch|migrate|move|transition|port|convert)\s+from\s+(.+?)\s+to\s+(.+)$/i,
  );
  if (m && m[1] && m[2]) {
    rejectedPhrase = m[1];
    const split = splitChoiceAndContext(m[2]);
    chosenPhrase = split.choice;
    matched = true;
  }

  // Switch/migrate to Y from X
  if (!matched) {
    m = lower.match(
      /^(?:.*?\b)?(?:switch|migrate|move|transition|port|convert)\s+to\s+(.+?)\s+from\s+(.+)$/i,
    );
    if (m && m[1] && m[2]) {
      const split = splitChoiceAndContext(m[1]);
      chosenPhrase = split.choice;
      rejectedPhrase = m[2];
      matched = true;
    }
  }

  // Drop/remove/replace/deprecate X in favour of Y
  if (!matched) {
    m = lower.match(
      /^(?:.*?\b)?(?:drop|remove|replace|swap|deprecate|retire|reject)\s+(.+?)\s+(?:in\s+favou?r\s+of|for|with)\s+(.+)$/i,
    );
    if (m && m[1] && m[2]) {
      rejectedPhrase = m[1];
      const split = splitChoiceAndContext(m[2]);
      chosenPhrase = split.choice;
      matched = true;
    }
  }

  // X instead of / rather than / over Y (covers "Use X over Y" and
  // "Prefer X over Y").
  if (!matched) {
    m = raw.match(/^(.+?)\s+(?:instead of|rather than|over)\s+(.+?)(?:\s+for\s+(.+))?$/i);
    if (m && m[1] && m[2]) {
      const left = stripLeadingVerb(m[1]);
      negated = left.negated;
      const leftSplit = splitChoiceAndContext(left.text);
      chosenPhrase = leftSplit.choice;
      const rightSplit = splitChoiceAndContext(m[2]);
      rejectedPhrase = rightSplit.choice;
      matched = true;
    }
  }

  // Prefer X to Y
  if (!matched) {
    m = raw.match(/^(?:.*?\b)?prefer\s+(.+?)\s+to\s+(.+?)(?:\s+for\s+(.+))?$/i);
    if (m && m[1] && m[2]) {
      chosenPhrase = m[1];
      rejectedPhrase = m[2];
      matched = true;
    }
  }

  // Leading negative verb ("Avoid X", "Do not use X", "Never X")
  if (!matched) {
    m = raw.match(
      /^(?:we\s+)?(?:should\s+)?(?:avoid|avoiding|do not use|don't use|never use|never|stop using|stop|no longer use|reject|do not|don't)\s+(.+)$/i,
    );
    if (m && m[1]) {
      negated = true;
      const split = splitChoiceAndContext(m[1]);
      chosenPhrase = split.choice;
      matched = true;
    }
  }

  // Leading positive verb ("Use X", "Adopt X", "Switched to X", "Keep X")
  if (!matched) {
    m = raw.match(
      /^(?:we\s+)?(?:should\s+)?(?:use|uses|using|adopt|adopts|adopted|choose|chose|chosen|pick|prefer|go with|going with|standardize on|standardise on|opt for|favor|favour|select|keep|introduce|add|implement|enable|disable|set|pin|store|serve|run|build|write|emit|make|apply|fall back to|default to|stick with|continue with|switch to|migrate to|move to|transition to|convert to)\s+(.+)$/i,
    );
    if (m && m[1]) {
      const split = splitChoiceAndContext(m[1]);
      chosenPhrase = split.choice;
      matched = true;
    }
  }

  if (!matched) return empty;

  // Normalize negation: a negated claim ("Avoid X", "Do not use X") states a
  // REJECTION of X, not a choice of X. Moving the target into `rejected` makes
  // "Avoid MySQL for JSONB" agree with "Use PostgreSQL over MySQL for JSONB"
  // instead of looking like a conflict.
  let chosen = phraseTokens(chosenPhrase);
  let rejected = phraseTokens(rejectedPhrase);
  if (negated && chosen.length > 0) {
    const merged = [...rejected];
    for (const t of chosen) if (!merged.includes(t)) merged.push(t);
    rejected = merged;
    chosen = [];
  }
  const context = contextTokens(raw, chosen, rejected);
  if (chosen.length === 0 && rejected.length === 0) return empty;
  return {
    chosen,
    rejected,
    context,
    negated,
    is_claim: chosen.length > 0 || rejected.length > 0,
  };
}

export type ContradictionReason =
  | 'negation'
  | 'opposing_choice'
  | 'anchor_conflict'
  | 'choice_conflict';

export interface ContradictionDetection {
  reason: ContradictionReason;
  confidence: number;
}

function anchorsForConflict(
  a: DecisionRow,
  b: DecisionRow,
): {
  compatible: boolean;
  match: boolean;
} {
  const aSym = a.symbol_id || null;
  const bSym = b.symbol_id || null;
  const aFile = a.file_path || null;
  const bFile = b.file_path || null;
  // Two decisions anchored to different symbols are different subjects.
  if (aSym && bSym && aSym !== bSym) return { compatible: false, match: false };
  if (!aSym && !bSym && aFile && bFile && aFile !== bFile) {
    return { compatible: false, match: false };
  }
  const match =
    (!!aSym && !!bSym && aSym === bSym) ||
    (!aSym && !bSym && !!aFile && !!bFile && aFile === bFile);
  return { compatible: true, match };
}

/**
 * Deterministic contradiction heuristic between two decision rows. Returns
 * null unless the pair expresses opposing choices for the same subject.
 */
export function detectContradiction(a: DecisionRow, b: DecisionRow): ContradictionDetection | null {
  if (a.project_root !== b.project_root) return null;
  if (!CONFLICT_TYPES.has(a.type) || !CONFLICT_TYPES.has(b.type)) return null;
  const anchors = anchorsForConflict(a, b);
  if (!anchors.compatible) return null;

  const ca = parseChoiceClaim(a.title ?? '');
  const cb = parseChoiceClaim(b.title ?? '');
  if (!ca.is_claim || !cb.is_claim) {
    // Same explicit code anchor + same type can still conflict if titles are
    // distinct (not near-duplicates).
    if (anchors.match && a.type === b.type) {
      const sim = decisionPairSimilarity(a, b);
      if (sim.score < 0.75) return { reason: 'anchor_conflict', confidence: 0.7 };
    }
    return null;
  }

  // Pure-rejection claims ("Avoid X" — normalized to rejected-only) conflict
  // ONLY when the other row explicitly chooses the avoided target. Otherwise
  // they agree or are unrelated: "Avoid MySQL for JSONB" is consistent with
  // both "Use PostgreSQL for JSONB" and "Use PostgreSQL over MySQL for JSONB".
  if (ca.chosen.length === 0 || cb.chosen.length === 0) {
    if (
      intersectionSize(ca.rejected, cb.chosen) > 0 ||
      intersectionSize(cb.rejected, ca.chosen) > 0
    ) {
      return { reason: 'negation', confidence: 0.92 };
    }
    return null;
  }

  // Directional: one rejects what the other chooses ("Use MySQL" vs
  // "Use PostgreSQL over MySQL").
  if (
    intersectionSize(ca.chosen, cb.rejected) > 0 ||
    intersectionSize(cb.chosen, ca.rejected) > 0
  ) {
    return { reason: 'opposing_choice', confidence: 0.95 };
  }

  const chosenOverlap = intersectionValues(ca.chosen, cb.chosen);
  if (chosenOverlap.length > 0) {
    if (ca.negated !== cb.negated) {
      return { reason: 'negation', confidence: 0.92 };
    }
    // Same direction/choice — a duplicate/refinement, not a contradiction.
    return null;
  }

  // Disjoint chosen technologies: conflicting only when they share a
  // concrete subject context (or the same anchor).
  if (anchors.match) return { reason: 'anchor_conflict', confidence: 0.86 };

  const sharedContext = intersectionValues(ca.context, cb.context);
  if (sharedContext.length > 0) {
    const minCtx = Math.min(ca.context.length, cb.context.length);
    const ratio = minCtx > 0 ? sharedContext.length / minCtx : 0;
    if (ratio >= 0.5) {
      return {
        reason: 'choice_conflict',
        confidence: sharedContext.length >= 2 ? 0.78 : 0.68,
      };
    }
  }
  return null;
}

export interface ContradictionPair {
  a_id: number;
  b_id: number;
  a_title: string;
  b_title: string;
  reason: ContradictionReason;
  confidence: number;
  winner_id: number;
  loser_id: number;
}

export interface ContradictionOptions {
  minConfidence?: number;
  now?: Date;
}

function conflictWinner(a: DecisionRow, b: DecisionRow): DecisionRow {
  // Winner = higher provenance/confidence, then newer validity, then newer id.
  const pa = provenanceRank(a);
  const pb = provenanceRank(b);
  if (pa !== pb) return pa > pb ? a : b;
  const ca = effectiveConfidence(a);
  const cb = effectiveConfidence(b);
  if (ca !== cb) return ca > cb ? a : b;
  const va = rowValidityMs(a);
  const vb = rowValidityMs(b);
  if (va !== vb) return va > vb ? a : b;
  return a.id >= b.id ? a : b;
}

/**
 * Find all contradiction pairs among `rows`. Pairs are unique (i < j),
 * scoped within a project, and ordered deterministically.
 */
export function findContradictionPairs(
  rows: DecisionRow[],
  opts: ContradictionOptions = {},
): ContradictionPair[] {
  const minConfidence = clamp01(opts.minConfidence ?? 0.6);
  const pool = rows.slice(0, 2000);
  const out: ContradictionPair[] = [];
  for (let i = 0; i < pool.length; i++) {
    for (let j = i + 1; j < pool.length; j++) {
      const a = pool[i];
      const b = pool[j];
      if (a.project_root !== b.project_root) continue;
      const hit = detectContradiction(a, b);
      if (!hit || hit.confidence < minConfidence) continue;
      const winner = conflictWinner(a, b);
      const loser = winner.id === a.id ? b : a;
      out.push({
        a_id: a.id,
        b_id: b.id,
        a_title: a.title,
        b_title: b.title,
        reason: hit.reason,
        confidence: hit.confidence,
        winner_id: winner.id,
        loser_id: loser.id,
      });
    }
  }
  out.sort((x, y) => {
    if (y.confidence !== x.confidence) return y.confidence - x.confidence;
    return x.a_id - y.a_id || x.b_id - y.b_id;
  });
  return out;
}

// ════════════════════════════════════════════════════════════════════════
// 4. STALENESS / QUALITY RANKING
// ════════════════════════════════════════════════════════════════════════

export type StalenessReason =
  | 'expired'
  | 'low_confidence'
  | 'aged'
  | 'low_quality'
  | 'code_stale'
  | 'invalid_link'
  | 'superseded';

export interface StalenessAssessment {
  /** Hard stale — safe to omit from curated context. `aged` is separate. */
  stale: boolean;
  /** Soft: older than `staleAfterDays` but not otherwise broken. */
  aged: boolean;
  reasons: StalenessReason[];
  age_days: number | null;
  /** Multiplicative ranking penalty in (0, 1]. */
  penalty: number;
  link_status?: string;
  superseded_by?: number;
}

export interface StalenessOptions {
  now?: Date;
  staleAfterDays?: number;
  lowConfidenceThreshold?: number;
  supersededBy?: number;
  projectRoot?: string;
  checkLinks?: boolean;
  checkFilesystem?: boolean;
  link?: CodeLinkValidation;
}

const HARD_STALE_REASONS = new Set<StalenessReason>([
  'expired',
  'low_confidence',
  'low_quality',
  'code_stale',
  'invalid_link',
  'superseded',
]);

function rowUpdatedMs(row: DecisionRow): number {
  if (typeof row.updated_at === 'number' && Number.isFinite(row.updated_at)) {
    return row.updated_at;
  }
  if (typeof row.updated_at === 'string') {
    const parsed = Date.parse(row.updated_at);
    if (Number.isFinite(parsed)) return parsed;
  }
  return rowValidityMs(row);
}

function rowValidityMs(row: DecisionRow): number {
  const v = Date.parse(row.valid_from ?? '');
  if (Number.isFinite(v)) return v;
  const c = Date.parse(row.created_at ?? '');
  return Number.isFinite(c) ? c : 0;
}

function rowAgeDays(row: DecisionRow, now: Date): number | null {
  const iso = row.created_at || row.valid_from;
  if (!iso) return null;
  const ms = Date.parse(iso);
  if (!Number.isFinite(ms)) return null;
  return Math.max(0, (now.getTime() - ms) / 86_400_000);
}

function provenanceRank(row: DecisionRow): number {
  if (row.source === 'manual') return 4;
  if (row.review_status === 'approved') return 3;
  if (row.source === 'auto') return 2;
  return 1;
}

function effectiveConfidence(row: DecisionRow): number {
  if (row.source === 'manual') return 1;
  const c = Number(row.confidence);
  return Number.isFinite(c) ? clamp01(c) : 0.5;
}

/** Assess whether a single decision is stale/degraded. Never throws. */
export function assessDecisionStaleness(
  row: DecisionRow,
  opts: StalenessOptions = {},
): StalenessAssessment {
  const now = opts.now ?? new Date();
  const staleAfterDays = Math.max(1, opts.staleAfterDays ?? 365);
  const lowConfThreshold = clamp01(opts.lowConfidenceThreshold ?? 0.45);
  const reasons: StalenessReason[] = [];
  let penalty = 1;
  let linkStatus: string | undefined;

  const ageDays = rowAgeDays(row, now);
  const aged = ageDays !== null && ageDays > staleAfterDays;
  if (aged) {
    reasons.push('aged');
    penalty *= 0.78;
  }

  if (row.valid_until) {
    const untilMs = Date.parse(row.valid_until);
    if (Number.isFinite(untilMs) && untilMs <= now.getTime()) {
      reasons.push('expired');
      penalty = 0;
    }
  }

  const confidence = effectiveConfidence(row);
  if (
    row.source !== 'manual' &&
    row.review_status !== 'approved' &&
    confidence < lowConfThreshold
  ) {
    reasons.push('low_confidence');
    penalty *= 0.5;
  }

  if (
    (row.source === 'mined' || row.source === 'auto') &&
    minedDecisionRejectReason(row.title ?? '', row.content ?? '') !== null
  ) {
    reasons.push('low_quality');
    penalty *= 0.2;
  }

  // Code link: prefer pre-computed link assessment; otherwise validate the
  // path syntax and (when projectRoot is supplied) on-disk existence.
  let link = opts.link;
  if (
    !link &&
    (opts.projectRoot !== undefined || opts.checkLinks === true) &&
    opts.checkLinks !== false
  ) {
    try {
      link = validateDecisionCodeLink(row, {
        projectRoot: opts.projectRoot ?? row.project_root,
        checkFilesystem: opts.checkFilesystem,
      });
    } catch {
      link = undefined;
    }
  }
  if (link) {
    linkStatus = link.status;
    if (link.status === 'symbol_missing' || link.status === 'code_changed') {
      reasons.push('code_stale');
      penalty *= 0.3;
    } else if (
      link.status === 'invalid_path' ||
      link.status === 'path_escape' ||
      link.status === 'file_missing' ||
      link.status === 'invalid_symbol'
    ) {
      reasons.push('invalid_link');
      penalty *= 0.45;
    }
  } else if ((row as DecisionRow & { stale?: boolean }).stale === true) {
    reasons.push('code_stale');
    penalty *= 0.3;
  }

  if (opts.supersededBy !== undefined) {
    reasons.push('superseded');
    penalty *= 0.25;
  }

  const stale = reasons.some((r) => HARD_STALE_REASONS.has(r));
  return {
    stale,
    aged,
    reasons,
    age_days: ageDays === null ? null : Number(ageDays.toFixed(1)),
    penalty: Math.max(0.02, penalty),
    ...(linkStatus ? { link_status: linkStatus } : {}),
    ...(opts.supersededBy !== undefined ? { superseded_by: opts.supersededBy } : {}),
  };
}

// ── Query relevance ─────────────────────────────────────────────────────

function fieldMatchesTerm(fieldNormalized: string, fieldStems: Set<string>, term: string): boolean {
  const normTerm = normalizeDecisionText(term);
  if (!normTerm) return false;
  if (fieldNormalized.includes(normTerm)) return true;
  const termTokens = normTerm.split(/\s+/).filter(Boolean);
  if (termTokens.length === 0) return false;
  for (const t of termTokens) {
    if (!fieldStems.has(stemDecisionToken(t))) return false;
  }
  return true;
}

/** Lexical relevance of a row to a plain-text query (0..1). */
export function lexicalRelevance(
  row: Pick<DecisionRow, 'title' | 'content' | 'tags'>,
  queryText: string,
): number {
  const terms = normalizeDecisionText(queryText).split(/\s+/).filter(Boolean);
  if (terms.length === 0) return 1;
  const uniqueTerms = [...new Set(terms)];
  const titleNorm = normalizeDecisionText(row.title ?? '');
  const contentNorm = normalizeDecisionText(row.content ?? '');
  const tagsRaw = parseDecisionTags(row.tags);
  const tagsNorm = normalizeDecisionText(tagsRaw.join(' '));
  const stemSet = (norm: string): Set<string> =>
    new Set(
      norm
        .split(/\s+/)
        .filter(Boolean)
        .map((t) => stemDecisionToken(t)),
    );
  const titleStems = stemSet(titleNorm);
  const contentStems = stemSet(contentNorm);
  const tagStems = stemSet(tagsNorm);

  let matched = 0;
  let weight = 0;
  for (const term of uniqueTerms) {
    let best = 0;
    if (fieldMatchesTerm(titleNorm, titleStems, term)) best = 3;
    else if (fieldMatchesTerm(tagsNorm, tagStems, term)) best = 2;
    else if (fieldMatchesTerm(contentNorm, contentStems, term)) best = 1;
    if (best > 0) {
      matched++;
      weight += best;
    }
  }
  if (matched === 0) return 0;
  const coverage = matched / uniqueTerms.length;
  const strength = weight / (3 * uniqueTerms.length);
  const fullPhrase = normalizeDecisionText(queryText);
  const phraseBonus =
    fullPhrase.length >= 6 && (titleNorm.includes(fullPhrase) || contentNorm.includes(fullPhrase))
      ? 0.12
      : 0;
  return clamp01(coverage * 0.62 + strength * 0.38 + phraseBonus);
}

// ── Composite quality score ─────────────────────────────────────────────

export interface QualityScoreOptions {
  now?: Date;
  queryText?: string;
  queryTerms?: string[];
  projectRoot?: string;
  checkLinks?: boolean;
  checkFilesystem?: boolean;
  useHeat?: boolean;
  staleAfterDays?: number;
  lowConfidenceThreshold?: number;
  supersededBy?: number;
  link?: CodeLinkValidation;
  staleness?: StalenessAssessment;
}

/**
 * Composite score in roughly (0, 2]:
 *   provenance × confidence × freshness × heat × relevance × link × staleness
 */
export function computeDecisionQualityScore(
  row: DecisionRow,
  opts: QualityScoreOptions = {},
): number {
  const now = opts.now ?? new Date();

  // Confidence + provenance prior.
  const provenance = provenanceRank(row);
  const provenanceWeight =
    provenance === 4 ? 1 : provenance === 3 ? 0.95 : provenance === 2 ? 0.82 : 0.74;
  const confidence = effectiveConfidence(row);
  const baseFactor = provenanceWeight * (0.62 + 0.38 * confidence);

  // Freshness: 180-day half-life floored at 0.45 so old-but-authoritative
  // decisions remain discoverable, just below recent ones.
  const ageDays = rowAgeDays(row, now);
  const freshness = ageDays === null ? 0.75 : 0.45 + 0.55 * Math.exp(-ageDays / 180);

  // Recall heat (optional knob — wake-up stable sections turn this off).
  let heatFactor = 1;
  if (opts.useHeat !== false) {
    const hits = Math.max(0, row.hit_count ?? 0);
    if (hits > 0) heatFactor = 1 + Math.min(0.35, Math.log1p(hits) / 12);
  }

  // Query relevance.
  let relevanceFactor = 1;
  const query = opts.queryText?.trim();
  if (query) {
    const rel = lexicalRelevance(row, query);
    relevanceFactor = rel > 0 ? 0.15 + 0.85 * rel : 0.1;
  }

  // Code-link validation factor.
  let linkStatus = opts.link?.status;
  if (!linkStatus && opts.projectRoot && opts.checkLinks !== false) {
    try {
      linkStatus = validateDecisionCodeLink(row, {
        projectRoot: opts.projectRoot,
        checkFilesystem: opts.checkFilesystem,
      }).status;
    } catch {
      linkStatus = undefined;
    }
  }
  let linkFactor = 1;
  if (linkStatus) {
    switch (linkStatus) {
      case 'ok':
        linkFactor = 1.04;
        break;
      case 'unlinked':
        linkFactor = 1;
        break;
      case 'file_missing':
        linkFactor = 0.55;
        break;
      case 'invalid_symbol':
        linkFactor = 0.5;
        break;
      case 'code_changed':
      case 'symbol_missing':
        linkFactor = 0.35;
        break;
      case 'invalid_path':
      case 'path_escape':
        linkFactor = 0.3;
        break;
      default:
        linkFactor = 1;
    }
  }

  const staleness =
    opts.staleness ??
    assessDecisionStaleness(row, {
      now,
      staleAfterDays: opts.staleAfterDays,
      lowConfidenceThreshold: opts.lowConfidenceThreshold,
      supersededBy: opts.supersededBy,
      projectRoot: opts.projectRoot,
      checkLinks: opts.checkLinks,
      checkFilesystem: opts.checkFilesystem,
      link: opts.link,
    });

  return baseFactor * freshness * heatFactor * relevanceFactor * linkFactor * staleness.penalty;
}

export interface RankOptions extends QualityScoreOptions {
  rankByProvenance?: boolean;
}

function compareDecisionsForRank(
  a: DecisionRow,
  b: DecisionRow,
  scoreA: number,
  scoreB: number,
  rankByProvenance: boolean,
): number {
  if (scoreB !== scoreA) return scoreB - scoreA;
  if (rankByProvenance) {
    const pa = provenanceRank(a);
    const pb = provenanceRank(b);
    if (pa !== pb) return pb - pa;
  }
  const va = rowValidityMs(a);
  const vb = rowValidityMs(b);
  if (va !== vb) return vb - va;
  const ua = rowUpdatedMs(a);
  const ub = rowUpdatedMs(b);
  if (ua !== ub) return ub - ua;
  return (b.id ?? 0) - (a.id ?? 0);
}

/**
 * Rank decisions by the composite quality score (confidence, provenance,
 * freshness, heat, optional query relevance, code-link health, staleness).
 * Deterministic tie-breaks: provenance (optional), validity recency, update
 * recency, id desc.
 */
export function rankDecisions(rows: DecisionRow[], opts: RankOptions = {}): DecisionRow[] {
  const rankByProvenance = opts.rankByProvenance !== false;
  const now = opts.now ?? new Date();
  const linkByRow = new Map<number, CodeLinkValidation>();
  const staleByRow = new Map<number, StalenessAssessment>();
  if (opts.projectRoot && opts.checkLinks !== false) {
    for (const row of rows) {
      try {
        const link = validateDecisionCodeLink(row, {
          projectRoot: opts.projectRoot,
          checkFilesystem: opts.checkFilesystem,
        });
        linkByRow.set(row.id, link);
        staleByRow.set(
          row.id,
          assessDecisionStaleness(row, {
            now,
            projectRoot: opts.projectRoot,
            checkFilesystem: opts.checkFilesystem,
            link,
            staleAfterDays: opts.staleAfterDays,
            lowConfidenceThreshold: opts.lowConfidenceThreshold,
            supersededBy: opts.supersededBy,
          }),
        );
      } catch {
        /* fail-open */
      }
    }
  }
  const scored = rows.map((row) => ({
    row,
    score: computeDecisionQualityScore(row, {
      ...opts,
      now,
      link: linkByRow.get(row.id) ?? opts.link,
      staleness: staleByRow.get(row.id) ?? opts.staleness,
    }),
  }));
  scored.sort((a, b) => compareDecisionsForRank(a.row, b.row, a.score, b.score, rankByProvenance));
  return scored.map((s) => s.row);
}

// ════════════════════════════════════════════════════════════════════════
// 5. CURATION / CAPPING
// ════════════════════════════════════════════════════════════════════════

export interface CurationOptions extends RankOptions {
  maxItems?: number;
  minDuplicateSimilarity?: number;
  dropDuplicates?: boolean;
  dropStale?: boolean;
  dropAged?: boolean;
  resolveContradictions?: boolean;
  detectContradictions?: boolean;
  contradictionMinConfidence?: number;
}

export interface CurationResult {
  rows: DecisionRow[];
  total_candidates: number;
  included: number;
  dropped: {
    duplicates: number;
    stale: number;
    contradicted: number;
    overflow: number;
  };
  duplicate_groups: NearDuplicateGroup[];
  contradictions: ContradictionPair[];
  assessments: Map<number, StalenessAssessment>;
  removed_ids: {
    duplicates: number[];
    stale: number[];
    contradicted: number[];
    overflow: number[];
  };
}

/**
 * Read-side curation: dedupe near-duplicates, drop hard-stale/noisy rows,
 * resolve contradictions by keeping the winner, rank by quality/relevance,
 * and cap to `maxItems`. Pure — never mutates input or storage.
 */
export function curateDecisionRows(
  rows: DecisionRow[],
  opts: CurationOptions = {},
): CurationResult {
  const now = opts.now ?? new Date();
  const dropDuplicates = opts.dropDuplicates !== false;
  const dropStale = opts.dropStale !== false;
  const detectContradictions = opts.detectContradictions !== false;
  const resolveContradictions = opts.resolveContradictions !== false;
  const rankByProvenance = opts.rankByProvenance !== false;

  // 1. Near-duplicate groups (skip contradictions).
  const duplicate_groups = dropDuplicates
    ? findNearDuplicateGroups(rows, {
        minSimilarity: opts.minDuplicateSimilarity,
        requireSameType: true,
        requireSameProject: true,
        activeOnly: true,
      })
    : [];
  const duplicateIds = new Set<number>();
  for (const g of duplicate_groups) {
    for (const id of g.duplicateIds) duplicateIds.add(id);
  }
  let working = dropDuplicates ? rows.filter((r) => !duplicateIds.has(r.id)) : [...rows];

  // 2. Contradiction detection + optional winner/loser resolution.
  const contradictions = detectContradictions
    ? findContradictionPairs(working, {
        minConfidence: opts.contradictionMinConfidence,
        now,
      })
    : [];
  const supersededBy = new Map<number, number>();
  if (resolveContradictions) {
    for (const pair of contradictions) {
      if (!supersededBy.has(pair.loser_id)) supersededBy.set(pair.loser_id, pair.winner_id);
    }
  }

  // 3. Staleness assessment.
  const linkByRow = new Map<number, CodeLinkValidation>();
  const assessments = new Map<number, StalenessAssessment>();
  for (const row of working) {
    let link: CodeLinkValidation | undefined;
    if (opts.projectRoot && opts.checkLinks !== false) {
      try {
        link = validateDecisionCodeLink(row, {
          projectRoot: opts.projectRoot,
          checkFilesystem: opts.checkFilesystem,
        });
        linkByRow.set(row.id, link);
      } catch {
        link = undefined;
      }
    }
    const superseded_by = resolveContradictions ? supersededBy.get(row.id) : undefined;
    assessments.set(
      row.id,
      assessDecisionStaleness(row, {
        now,
        staleAfterDays: opts.staleAfterDays,
        lowConfidenceThreshold: opts.lowConfidenceThreshold,
        supersededBy: superseded_by,
        projectRoot: opts.projectRoot ?? row.project_root,
        checkLinks: opts.checkLinks,
        checkFilesystem: opts.checkFilesystem,
        link,
      }),
    );
  }

  const staleRemovedIds: number[] = [];
  const contradictedRemovedIds: number[] = [];
  if (dropStale) {
    const kept: DecisionRow[] = [];
    for (const row of working) {
      const a = assessments.get(row.id)!;
      if (a.stale) {
        if (a.reasons.includes('superseded')) contradictedRemovedIds.push(row.id);
        else staleRemovedIds.push(row.id);
        continue;
      }
      if (opts.dropAged && a.aged) {
        staleRemovedIds.push(row.id);
        continue;
      }
      kept.push(row);
    }
    working = kept;
  }

  // 4. Rank remaining candidates by composite score.
  const rankNow = now;
  const scored = working.map((row) => ({
    row,
    score: computeDecisionQualityScore(row, {
      ...opts,
      now: rankNow,
      queryText: opts.queryText,
      queryTerms: opts.queryTerms,
      projectRoot: opts.projectRoot,
      checkLinks: opts.checkLinks,
      checkFilesystem: opts.checkFilesystem,
      link: linkByRow.get(row.id),
      staleness: assessments.get(row.id),
    }),
  }));
  scored.sort((a, b) => compareDecisionsForRank(a.row, b.row, a.score, b.score, rankByProvenance));
  const ranked = scored.map((s) => s.row);

  const maxItems = opts.maxItems === undefined ? ranked.length : Math.max(0, opts.maxItems);
  const finalRows = ranked.slice(0, maxItems);
  const overflow = ranked.slice(maxItems).map((r) => r.id);

  return {
    rows: finalRows,
    total_candidates: rows.length,
    included: finalRows.length,
    dropped: {
      duplicates: duplicateIds.size,
      stale: staleRemovedIds.length,
      contradicted: contradictedRemovedIds.length,
      overflow: overflow.length,
    },
    duplicate_groups,
    contradictions,
    assessments,
    removed_ids: {
      duplicates: [...duplicateIds],
      stale: staleRemovedIds,
      contradicted: contradictedRemovedIds,
      overflow,
    },
  };
}

// ════════════════════════════════════════════════════════════════════════
// 6. CONCISE PROMPT-FRIENDLY FORMATTING
// ════════════════════════════════════════════════════════════════════════

function capText(s: string, maxChars: number): string {
  const clean = (s ?? '').replace(/\s+/g, ' ').trim();
  if (clean.length <= maxChars) return clean;
  if (maxChars <= 1) return clean.slice(0, maxChars);
  const budget = maxChars - 1;
  let cut = clean.slice(0, budget);
  const lastSpace = cut.lastIndexOf(' ');
  // Only back up to a word boundary if it doesn't discard most of the budget
  // (a single giant token still needs a hard slice).
  if (lastSpace > Math.floor(budget * 0.55)) cut = cut.slice(0, lastSpace);
  return `${cut.trimEnd()}…`;
}

/** One-line summary from content: first sentence, whitespace-normalised,
 *  word-boundary-truncated to `maxChars` (default 160). */
export function summarizeDecisionContent(
  content: string | null | undefined,
  maxChars = 160,
): string {
  const flat = (content ?? '').replace(/\s+/g, ' ').trim();
  if (!flat) return '';
  const match = flat.match(/^.*?[.!?](\s|$)/);
  const first = (match ? match[0] : flat).trim();
  if (first.length <= maxChars) return first;
  return capText(first, maxChars);
}

export interface DecisionPromptFormatOptions {
  /** Max characters for the title. Default 110. */
  maxTitleChars?: number;
  /** Max characters for the summary. Default 120. */
  maxSummaryChars?: number;
  includeType?: boolean;
  includeSummary?: boolean;
  includeAnchors?: boolean;
  includeMetadata?: boolean;
  /** Hard per-line character cap (0/undefined = unlimited). */
  maxLineChars?: number;
}

/**
 * Format one decision as a compact prompt-friendly line:
 *   `#12 [tech_choice] Use Redis for session cache — Moved sessions to Redis. (src/cache.ts; conf 0.85)`
 * Omit summary/metadata/anchors selectively for even tighter contexts.
 */
export function formatDecisionLine(
  row: DecisionRow,
  opts: DecisionPromptFormatOptions = {},
): string {
  const maxTitle = opts.maxTitleChars ?? 110;
  const maxSummary = opts.maxSummaryChars ?? 120;
  const title = capText(row.title ?? '', maxTitle);
  const parts: string[] = [`#${row.id}`];
  if (opts.includeType !== false) parts.push(`[${row.type}]`);
  parts.push(title);
  let line = parts.join(' ');

  if (opts.includeSummary !== false && row.content) {
    const summary = summarizeDecisionContent(row.content, maxSummary);
    if (summary && normalizeDecisionText(summary) !== normalizeDecisionText(row.title ?? '')) {
      line += ` — ${summary}`;
    }
  }

  if (opts.includeAnchors !== false) {
    const anchors: string[] = [];
    if (row.symbol_id) anchors.push(row.symbol_id);
    else if (row.file_path) anchors.push(row.file_path);
    if (anchors.length > 0) line += ` [${anchors.join('; ')}]`;
  }

  if (opts.includeMetadata !== false) {
    const meta: string[] = [];
    const conf = effectiveConfidence(row);
    if (row.source !== 'manual' && conf < 1) meta.push(`conf ${conf.toFixed(2)}`);
    if (row.source === 'mined') meta.push('mined');
    if (row.valid_from) {
      const date = row.valid_from.slice(0, 10);
      if (/^\d{4}-\d{2}-\d{2}$/.test(date)) meta.push(date);
    }
    if (meta.length > 0) line += ` (${meta.join('; ')})`;
  }

  if (opts.maxLineChars && opts.maxLineChars > 0) line = capText(line, opts.maxLineChars);
  return line;
}

/** Format an array of decisions as newline-separated compact lines. */
export function formatDecisionsForPrompt(
  rows: DecisionRow[],
  opts: DecisionPromptFormatOptions = {},
): string {
  return rows.map((r) => formatDecisionLine(r, opts)).join('\n');
}

/** Rough token estimate (1 token ≈ 4 chars) used for context budgets. */
export function estimateDecisionTokens(text: string): number {
  if (!text) return 0;
  return Math.ceil(text.length / 4);
}

export interface PromptContextOptions extends CurationOptions, DecisionPromptFormatOptions {
  /** Max items included in the rendered context. Default 8. */
  maxItems?: number;
  /** Include a short header line naming the project. Default true. */
  includeHeader?: boolean;
  projectName?: string;
}

export interface DecisionPromptContext {
  text: string;
  decisions: DecisionRow[];
  total_candidates: number;
  included: number;
  dropped: CurationResult['dropped'];
  contradictions: ContradictionPair[];
  estimated_tokens: number;
}

/**
 * End-to-end curated context builder: dedupe → stale filter → contradiction
 * resolution → quality/relevance ranking → cap → concise formatting.
 * This is the measurement harness entry point and a ready-to-use prompt
 * context builder for callers that inject decision memory.
 */
export function buildDecisionPromptContext(
  rows: DecisionRow[],
  opts: PromptContextOptions = {},
): DecisionPromptContext {
  const maxItems = Math.max(0, opts.maxItems ?? 8);
  const curated = curateDecisionRows(rows, { ...opts, maxItems });
  const lines = curated.rows.map((r) => formatDecisionLine(r, opts));
  const header =
    opts.includeHeader === false
      ? ''
      : `Decisions (${curated.included}/${curated.total_candidates}${opts.projectName ? `, ${opts.projectName}` : ''}):`;
  const text = [header, ...lines].filter((l) => l.length > 0).join('\n');
  return {
    text,
    decisions: curated.rows,
    total_candidates: curated.total_candidates,
    included: curated.included,
    dropped: curated.dropped,
    contradictions: curated.contradictions,
    estimated_tokens: estimateDecisionTokens(text),
  };
}

// ════════════════════════════════════════════════════════════════════════
// SMALL HELPERS
// ════════════════════════════════════════════════════════════════════════

function clamp01(n: number): number {
  if (!Number.isFinite(n)) return 0;
  if (n < 0) return 0;
  if (n > 1) return 1;
  return n;
}
