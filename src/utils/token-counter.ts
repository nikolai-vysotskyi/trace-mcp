/**
 * Token estimation for tool responses.
 *
 * Two estimators live here:
 *
 * 1. `estimateTokens` — the original chars/4 × 1.15 heuristic. It is kept
 *    BYTE-IDENTICAL because several calibration harnesses and budgets pin its
 *    exact output (state-recall, structured assembly, context bundle). On
 *    prose it is decent; on JSON, CJK and emoji it can be off by 50-70%.
 *
 * 2. The calibrated single-pass estimator (`estimateTokensAccurate` /
 *    `estimateTokensUpperBound` / `estimateTokensForBudget`). It walks the
 *    string once and models the BPE pre-tokenizer that both cl100k_base and
 *    o200k_base share:
 *      - words are priced by a measured per-letter-count curve that includes
 *        the absorbed single leading space (` foo` is one token),
 *      - punctuation runs are priced by a measured curve, with homogeneous
 *        runs (`────`, `====`) compressing like BPE merges do,
 *      - digits price ~1 token per 3 characters, hex/hash and mixed alnum
 *        runs (base64) get their own measured density,
 *      - script-specific per-character rates cover Han, kana, Hangul,
 *        Cyrillic, Arabic, combining marks, astral emoji and BMP symbols,
 *      - indentation runs collapse to roughly one token.
 *
 *    Constants were calibrated against `max(cl100k_base, o200k_base)` token
 *    counts over a 280-sample corpus of repository source, markdown, JSON,
 *    SQL, diffs, CJK, Cyrillic, Arabic, emoji, base64 and hash fixtures;
 *    `docs/quality/token-economy-server.md` records the measured error.
 *
 * No runtime dependency: `gpt-tokenizer` is a devDependency used only by the
 * calibration tests. The estimator is deterministic and O(n) in text length.
 */

/** Original heuristic — frozen for backward compatibility. */
export function estimateTokens(text: string): number {
  return Math.ceil((text.length / 4) * 1.15);
}

export type TokenEstimateMode = 'accurate' | 'conservative';

/** Measured per-character token count for words of length L (leading space absorbed). */
const WORD_C: readonly number[] = [
  0, 1, 1.007, 1.262, 1.262, 1.262, 1.262, 1.262, 1.278, 1.366, 1.447, 1.718, 1.982, 2.148, 2.425,
  3.009, 3.122, 3.531, 3.531, 3.667, 3.725, 3.725, 4.306, 4.306, 4.625,
];
const WORD_TAIL = 0.188;

/** Measured token count for punctuation runs of length L. */
const PUNCT_C: readonly number[] = [
  0, 1, 1.155, 1.543, 1.88, 2.208, 2.656, 3.111, 3.111, 5, 5, 5, 5, 7, 7, 7, 7, 9, 10, 10, 12,
];
const PUNCT_TAIL = 0.875;

/** Safety margin applied on top of the conservative weights for budget checks. */
const CONSERVATIVE_MARGIN = 1.08;

function lookupCurve(curve: readonly number[], tail: number, len: number): number {
  if (len <= 0) return 0;
  if (len < curve.length) return curve[len];
  return curve[curve.length - 1] + (len - (curve.length - 1)) * tail;
}

function isDigitCode(c: number): boolean {
  return c >= 48 && c <= 57;
}

function isHexCode(c: number): boolean {
  return isDigitCode(c) || (c >= 65 && c <= 70) || (c >= 97 && c <= 102);
}

function isAsciiLetterCode(c: number): boolean {
  return (c >= 65 && c <= 90) || (c >= 97 && c <= 122);
}

function isLatinAccentCode(c: number): boolean {
  return (
    (c >= 0x00c0 && c <= 0x024f && c !== 0x00d7 && c !== 0x00f7) || (c >= 0x1e00 && c <= 0x1eff)
  );
}

function isWordCode(c: number): boolean {
  return isAsciiLetterCode(c) || isLatinAccentCode(c);
}

function isPunctCode(c: number): boolean {
  return (
    (c >= 33 && c <= 47) || (c >= 58 && c <= 64) || (c >= 91 && c <= 96) || (c >= 123 && c <= 126)
  );
}

/** Raw physical estimate (fractional, before ceiling). */
function rawPhysicalTokens(text: string, conservative: boolean): number {
  const W_DIGIT = conservative ? 1.05 : 0.95;
  const W_NEWLINE = conservative ? 0.75 : 0.55;
  const W_SPACE_RUN = conservative ? 0.14 : 0.1;
  const W_ACCENT = conservative ? 0.7 : 0.5;
  const W_HAN = conservative ? 1.1 : 0.89;
  const W_KANA = conservative ? 1.25 : 1.05;
  const W_HANGUL = conservative ? 1.25 : 1.0;
  const W_CYRILLIC = conservative ? 0.5 : 0.43;
  const W_ARABIC = conservative ? 0.82 : 0.63;
  const W_OTHER = conservative ? 1.0 : 0.75;
  const W_COMB = conservative ? 0.6 : 0.35;
  const W_ASTRAL = conservative ? 2.95 : 2.45;
  const W_SYMBMP = conservative ? 1.5 : 1.2;
  const W_HASH = conservative ? 1.05 : 1.0;

  let sum = 0;
  const n = text.length;
  let i = 0;

  while (i < n) {
    const c = text.charCodeAt(i);

    if (c < 128) {
      // Hash-like hex run (sha, digest) — long enough to be a single dense run.
      if (isHexCode(c)) {
        let j = i;
        let hasDigit = false;
        while (j < n && isHexCode(text.charCodeAt(j))) {
          if (isDigitCode(text.charCodeAt(j))) hasDigit = true;
          j++;
        }
        if (j - i >= 16 && hasDigit) {
          sum += ((j - i) / 1.85) * W_HASH;
          i = j;
          continue;
        }
      }
      // Mixed alphanumeric run (base64, opaque ids/tokens).
      if (isAsciiLetterCode(c) || isDigitCode(c)) {
        let j = i;
        let hasLetter = false;
        let hasDigit = false;
        while (
          j < n &&
          (isAsciiLetterCode(text.charCodeAt(j)) || isDigitCode(text.charCodeAt(j)))
        ) {
          if (isAsciiLetterCode(text.charCodeAt(j))) hasLetter = true;
          else hasDigit = true;
          j++;
        }
        if (j - i >= 24 && hasLetter && hasDigit) {
          sum += ((j - i) / 1.55) * W_HASH;
          i = j;
          continue;
        }
      }
      // Word: consume ASCII letters and Latin accents as one word.
      if (isWordCode(c)) {
        const start = i;
        let accents = 0;
        while (i < n && isWordCode(text.charCodeAt(i))) {
          if (text.charCodeAt(i) >= 128) accents++;
          i++;
        }
        sum += lookupCurve(WORD_C, WORD_TAIL, i - start) + accents * W_ACCENT;
        continue;
      }
      // Digit run: ~1 token per 3 digits.
      if (isDigitCode(c)) {
        const start = i;
        while (i < n && isDigitCode(text.charCodeAt(i))) i++;
        sum += Math.ceil((i - start) / 3) * W_DIGIT;
        continue;
      }
      // Spaces: a single space before a word, digit or punctuation run is
      // absorbed into the following token; trailing spaces before newline
      // merge with it; runs of 2+ (indentation) are cheaper per char.
      if (c === 32) {
        const start = i;
        while (i < n && text.charCodeAt(i) === 32) i++;
        const run = i - start;
        const nextC = i < n ? text.charCodeAt(i) : -1;
        if (nextC === 10 || nextC === 13 || nextC === -1) {
          sum += Math.max(0, run - 4) * 0.08;
        } else if (run === 1 && (isPunctCode(nextC) || isWordCode(nextC) || isDigitCode(nextC))) {
          continue;
        } else if (run === 1) {
          sum += 0.2;
        } else {
          sum += run * W_SPACE_RUN;
        }
        continue;
      }
      if (c === 10) {
        sum += W_NEWLINE;
        i++;
        continue;
      }
      if (c === 13) {
        i += i + 1 < n && text.charCodeAt(i + 1) === 10 ? 2 : 1;
        sum += W_NEWLINE;
        continue;
      }
      if (isPunctCode(c)) {
        const start = i;
        while (i < n && isPunctCode(text.charCodeAt(i))) i++;
        const len = i - start;
        // A single punctuation char directly before a letter merges into the
        // following word's pre-token (`/foo`, `.ts`, `_budget`, `"name`), so it
        // is free — the word curve already prices the merged token.
        if (len === 1 && i < n && isWordCode(text.charCodeAt(i))) {
          continue;
        }
        // Homogeneous runs compress through BPE merges.
        let allSame = true;
        for (let k = start + 1; k < i; k++) {
          if (text.charCodeAt(k) !== c) {
            allSame = false;
            break;
          }
        }
        if (allSame && len >= 4) {
          const isAsciiP = c < 128;
          const perToken = c === 45 || c === 61 ? 40 : isAsciiP && c === 124 ? 4 : 8;
          sum += Math.max(1, Math.ceil(len / perToken));
        } else {
          sum += lookupCurve(PUNCT_C, PUNCT_TAIL, len);
        }
        continue;
      }
      // Control characters and remaining ASCII (DEL, vertical tab, NUL...):
      // never free — real tokenizers still emit at least part of a token.
      sum += conservative ? 0.6 : 0.4;
      i++;
      continue;
    }

    // ── Non-ASCII ────────────────────────────────────────────────────────
    if (isLatinAccentCode(c)) {
      let len = 0;
      let accents = 0;
      while (i < n && isWordCode(text.charCodeAt(i))) {
        if (text.charCodeAt(i) >= 128) accents++;
        len++;
        i++;
      }
      sum += lookupCurve(WORD_C, WORD_TAIL, len) + accents * W_ACCENT;
      continue;
    }
    i++;
    // Astral code point (surrogate pair).
    if (c >= 0xd800 && c <= 0xdbff && i < n) {
      const low = text.charCodeAt(i);
      if (low >= 0xdc00 && low <= 0xdfff) {
        i++;
        const cp = (c - 0xd800) * 0x400 + (low - 0xdc00) + 0x10000;
        if (cp >= 0x20000 && cp <= 0x3134f) sum += W_HAN;
        else sum += W_ASTRAL;
        continue;
      }
    }
    if (
      (c >= 0x4e00 && c <= 0x9fff) ||
      (c >= 0x3400 && c <= 0x4dbf) ||
      (c >= 0xf900 && c <= 0xfaff)
    ) {
      sum += W_HAN;
    } else if ((c >= 0x3040 && c <= 0x30ff) || (c >= 0x31f0 && c <= 0x31ff)) {
      sum += W_KANA;
    } else if (
      (c >= 0xac00 && c <= 0xd7a3) ||
      (c >= 0x1100 && c <= 0x11ff) ||
      (c >= 0x3130 && c <= 0x318f)
    ) {
      sum += W_HANGUL;
    } else if (c >= 0x0400 && c <= 0x04ff) {
      sum += W_CYRILLIC;
    } else if (c >= 0x0600 && c <= 0x06ff) {
      sum += W_ARABIC;
    } else if (
      (c >= 0x0300 && c <= 0x036f) ||
      (c >= 0x1ab0 && c <= 0x1aff) ||
      (c >= 0x20d0 && c <= 0x20ff) ||
      (c >= 0xfe20 && c <= 0xfe2f)
    ) {
      sum += W_COMB;
    } else if ((c >= 0x2000 && c <= 0x2bff) || c === 0xfe0f || (c >= 0x3000 && c <= 0x303f)) {
      // BMP symbol runs compress (box drawing, dashes, ZWJ).
      let j = i;
      let cnt = 1;
      while (j < n && text.charCodeAt(j) === c) {
        j++;
        cnt++;
      }
      sum += cnt >= 8 ? Math.ceil(cnt / 8) * 1.5 : W_SYMBMP * cnt;
      i = j;
    } else {
      sum += W_OTHER;
    }
  }

  return sum;
}

/**
 * Calibrated estimate for `text`.
 *
 * - `'accurate'`: mean expected token count (unbiased around the two common
 *   OpenAI BPE vocabularies).
 * - `'conservative'`: upper-leaning estimate with a safety margin; use this
 *   for budget enforcement where underestimating is the costly direction.
 */
export function estimateTokensCalibrated(
  text: string,
  mode: TokenEstimateMode = 'accurate',
): number {
  if (text.length === 0) return 0;
  const raw = rawPhysicalTokens(text, mode === 'conservative');
  return Math.ceil(mode === 'conservative' ? raw * CONSERVATIVE_MARGIN : raw);
}

/** Calibrated mean estimate (accurate mode). */
export function estimateTokensAccurate(text: string): number {
  return estimateTokensCalibrated(text, 'accurate');
}

/** Conservative upper-leaning estimate for budget enforcement. */
export function estimateTokensUpperBound(text: string): number {
  return estimateTokensCalibrated(text, 'conservative');
}

/**
 * Estimate the token cost of a JSON-serialized value. Serialization uses
 * compact `JSON.stringify`, matching the JSON wire format (`output_format`
 * omitted / `'json'`). Never pass multi-megabyte strings to a real tokenizer
 * just to check a budget — this is linear and dependency-free.
 */
export function estimateJsonTokens(
  value: unknown,
  mode: TokenEstimateMode = 'conservative',
): number {
  let text: string;
  try {
    text = JSON.stringify(value) ?? '';
  } catch {
    return 0;
  }
  return estimateTokensCalibrated(text, mode);
}
