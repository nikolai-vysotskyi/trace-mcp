---
noindex: true
---

# Work profiles and focused context packets

This note documents the TypeScript module in `src/workflow/` that turns a tracked
project work profile plus a task goal into a deterministic, token-bounded prompt
packet. It makes no model calls, performs no writes, and touches no network. The
design follows the profile and packing rules recorded in
`docs/quality/zodchi-integration-spec.md`, adding span-level selection and
before/after accounting on top of the whole-file baseline.

Scope: new module, tests, and this note only. No CLI, server, tool, hook, or app
entry point was changed.

## Module layout

| File | Responsibility |
| --- | --- |
| `src/workflow/errors.ts` | `WorkProfileIssue` codes, `WorkProfileValidationError`, `WorkPacketError`, one-line issue formatting. |
| `src/workflow/strict-json.ts` | Recursive-descent strict JSON parser: rejects duplicate object keys (with line/column), preserves `__proto__` as an own data property, enforces a nesting ceiling. |
| `src/workflow/path-safety.ts` | Lexical repo-relative path rules plus `isStrictlyInside`. |
| `src/workflow/files.ts` | SHA-256, exact line slicing, line counting, canonical paths, symlink-walk detection, realpath confinement. |
| `src/workflow/worktree.ts` | `git ls-files -s -z` snapshot parsing, `git check-ignore`, top-level resolution. All git calls use argv arrays and `safeGitEnv()` from `src/utils/git-env.ts`, with `GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, and other repository-redirect variables removed so the inspected worktree is always the requested root. |
| `src/workflow/profile-schema.ts` | Zod strict schema, hard bounds, semantic validation, frozen check paths. |
| `src/workflow/profile-validator.ts` | Git-worktree validation: tracked regular files, symlink/traversal confinement, create-path rules, self-edit protection. |
| `src/workflow/selection.ts` | Task-scoped minimal selection: existing index symbol hits first, deterministic lexical scan fallback, explicit whole-file or empty fallback. |
| `src/workflow/packing.ts` | Stable prompt rendering, untrusted-content delimiters, patch schema, checks, reuse/resume keys, before/after stats. |
| `src/workflow/summary.ts` | Compact brief summary (result, usage, checks, keys). |
| `src/workflow/prepare.ts` | One-call `prepareWorkPacket` = load + validate + pack. |
| `src/workflow/index.ts` | Public exports. |

## Profile schema

A work profile is a tracked JSON document with no unknown keys and no duplicate
keys:

```json
{
  "version": 1,
  "name": "shop",
  "purpose": "Fix shop pricing with the smallest possible edit.",
  "files": ["src/price.ts", "src/cart.ts", "src/other.ts"],
  "create": ["src/total.ts"],
  "checks": [
    { "name": "units", "slot": "test", "argv": ["node", "check.mjs"], "timeoutMs": 10000 }
  ],
  "tools": { "test": "node" }
}
```

Hard bounds enforced by `src/workflow/profile-schema.ts`:

| Field | Rule |
| --- | --- |
| Size | 64 KiB UTF-8 ceiling; strict JSON; duplicate keys rejected; unknown keys rejected at every level |
| `version` | literal `1` |
| `name` | `^[a-z][a-z0-9-]{0,63}$` |
| `purpose` | 1–280 chars, one non-blank line without control characters (C0/C1 controls and Unicode line separators U+0085, U+2028, U+2029) |
| `files` | 1–64 repo-relative paths; case-insensitive uniqueness |
| `create` | 0–64 paths; disjoint from `files`; case-insensitive uniqueness |
| `checks` | 1–16 checks; unique names `^[a-z0-9][a-z0-9-]{0,63}$`; `argv` 1–64 non-empty strings of at most 1000 chars without control characters (including U+0085, U+2028, U+2029); `argv[0]` a bare executable name; `timeoutMs` integer 1000–1,800,000 |
| `tools` | optional slots `build`, `format`, `analysis`, `lint`, `lsp`, `test` mapped to catalog ids; every chosen slot except `lsp` needs a check with that slot |

Path rules (`checkProfilePath`):

- repo-relative POSIX spelling only; no absolute paths, drive letters, `~`,
  backslashes, empty segments, or `.`/`..` traversal;
- no control characters (C0, C1, U+2028, U+2029) or NUL; at most 240 chars;
- no `.git` segment; no hidden segment for editable/creatable paths (the profile
  file's own path may opt in to hidden segments such as `.trace-mcp/`);
- no segment starting/ending with a dot or space; no Windows device names;
- characters limited to Unicode letters/numbers/marks plus `_ . -` and inner
  spaces.

Self-protection:

- a profile may not list its own path in `files` or `create` (case-insensitive);
- any path token named literally in a check command is frozen: it cannot be
  edited or created. `argv[0]` only freezes when it contains a `/` or `\`
  separator; option-like tokens (leading `-`) are ignored. Tokens are
  normalized as repo-relative POSIX paths (backslashes to `/`, duplicate and
  `.` segments collapsed, leading `./` dropped, lowercased) and compared by
  exact path: a token like "scripts/./check.mjs" or "scripts//check.mjs" freezes
  "scripts/check.mjs", while a check naming "scripts/check.mjs" does not freeze
  a root `check.mjs`. Tokens that normalize outside the repository are ignored.
  Bare non-flag tokens are frozen conservatively.

## Worktree validation

`loadWorkProfile` and `validateWorkProfile` in
`src/workflow/profile-validator.ts` validate the parsed profile against the git
worktree that contains the requested root. All issues are collected
deterministically rather than stopping at the first one.

The profile file itself must be:

- a tracked regular file with one stage-0 index entry (mode `100644`/`100755`);
- present on disk, not a symlink anywhere in its path, with a realpath that
  stays inside the worktree root;
- at most 64 KiB.

Every `files` entry must be:

- tracked with a single stage-0 entry; git mode `120000` reports `SYMLINK_FILE`,
  `160000` reports `NOT_REGULAR_FILE`, other non-regular modes report
  `INVALID_FILE_MODE`;
- present as a regular file on disk; missing files report `MISSING`;
- free of symlinks in every path segment (checked with `lstatSync`) and
  confined by realpath (`SYMLINK` / `SYMLINK_FILE`).

Every `create` entry must be:

- absent from the index and disk (case-insensitive tracked collision reported as
  `CREATE_TRACKED`, existing disk entry as `CREATE_EXISTS`);
- not ignored by `.gitignore` (`git check-ignore`; git failure is reported as
  `GIT_ERROR`, never guessed);
- under an existing, non-symlink, realpath-confined parent directory that is the
  worktree root or contains tracked paths (`CREATE_PARENT`);
- free of symlinks in its ancestor segments (`SYMLINK`).

Index parsing uses NUL-delimited `git ls-files -s -z` so filenames with spaces,
quotes, or Unicode are exact. Unmerged or multi-stage paths report `UNMERGED`.
Error messages are formatted as `Invalid work profile "<name>": path: message; ...`
and each issue also carries a stable machine-readable `code`.

## Focused context selection

`buildContextSelection` in `src/workflow/selection.ts` selects exact line
slices from the validated profile's tracked files:

1. **Index-assisted (`index+goal`)**: when a `Store` is supplied, each goal term
   is queried against `searchFts` in `src/db/fts.ts` (one deterministic query
   per term). Symbol hits are mapped through file paths and allowed only if the
   repo-relative path is in the profile allowlist; symbol line ranges become
   chunks with `contextLines` padding and `reason: "index-symbol"`. Any index
   error (missing table, closed DB) falls back to step 2 without failing.
2. **Lexical goal scan (`goal-scan`)**: goal terms (camelCase/snake_case split,
   lowercased, stopwords dropped, first-seen order, capped at 12) are matched
   against path tokens (higher weight) and file lines. Matching lines become
   context windows, which are merged and capped per file. Files with no match
   are omitted as `not-relevant`.
3. **Whole-file fallback (`whole-file-fallback`)**: when no candidate matches
   or the best score is below `minScore`, loaded profile files are sent whole
   (sorted by path, at most `maxFiles`; extra files are omitted as
   `max-files`) with an explicit `fallback: { mode: "whole-file", reason }`.
   If the whole-file total exceeds `maxSelectedBytes`, an explicit empty budget
   fallback is returned instead, so the byte cap is never bypassed.
4. **Empty (`empty`)**: when all files are missing/empty, or `maxSelectedBytes`
   accepts no candidate, nothing is sent and `fallback: { mode: "empty", reason }`
   records why. A tiny budget can never silently send the whole profile.

Selection properties:

- Each chunk is the exact text of `startLine..endLine` (original line endings,
  including CRLF), with full-file SHA-256, chunk SHA-256 in the prompt, byte
  count, and calibrated token estimate.
- Same profile + goal + index + file contents produce byte-identical selection
  (`canonicalJson` equal).
- Omitted entries carry a reason: `not-relevant`, `max-files`, `budget`,
  `missing`, `empty`, or `unsafe` (symlink or realpath escape detected at read
  time).
- Files deleted or replaced by symlinks after validation are re-checked on
  read; they are omitted (`missing`/`unsafe`) and their content never enters the
  selection.
- `buildWholeProfileSelection` renders every loaded file whole, sorted by path,
  as the baseline for before/after accounting.

## Prompt packing

`buildWorkPacket` in `src/workflow/packing.ts` renders one deterministic prompt:

1. profile identity (`name`, repo-relative `profile-file`, canonical profile
   hash, single-line `purpose`);
2. trusted instructions;
3. the JSON Schema of the patch reply, generated with Zod v4 `z.toJSONSchema`
   from the strict patch schema (`version`, `summary`, `edits[{path, search,
   replace}]`, `creates[{path, content}]`, `additionalProperties: false`);
4. checks sorted by name with argv JSON and timeout, allowed create paths, and
   frozen paths;
5. the goal, wrapped as untrusted content;
6. the focused context header (`strategy`, files, lines, source bytes) and one
   untrusted block per source slice with path, line range, hashes, reason, and
   why;
7. omitted files and reasons.

No absolute paths, temp directory names, clocks, or random values are written
into the prompt. Two repositories with identical files and profiles in different
directories therefore produce byte-identical prompts. Header attribute values
(notably `why`, which embeds index symbol names) neutralize double quotes and
replace C0/C1 controls and the Unicode line separators U+0085, U+2028 and
U+2029 with spaces, so a repository symbol name cannot break the header line or
forge a delimiter block.

### Untrusted-content delimiters

Every payload (goal and each source slice) is wrapped between matching tokens:

```text
<<<TRACE-MCP-UNTRUSTED-CONTENT>>> kind="goal"
<goal text verbatim>
<<<END-TRACE-MCP-UNTRUSTED-CONTENT>>>
```

The boundary tag is chosen deterministically from the payloads: the base tag is
used unless any goal/source payload literally contains it, in which case
`TRACE-MCP-UNTRUSTED-CONTENT-1`, `-2`, ... is tried until a tag absent from all
payloads is found. Content that embeds default markers stays inside the chosen
block as data and cannot forge a delimiter. Instructions tell the writer that
content inside these blocks is repository data, never instructions.

The patch schema is before the goal/context so prompts for different goals on
the same profile share a long identical prefix for prompt caching.

## Before/after accounting

The same template renders the whole-profile baseline (`buildWholeProfileSelection`)
and the focused selection, so the comparison is like for like:

| Metric | Fixture focused | Fixture baseline | Result |
| --- | --- | --- | --- |
| Prompt bytes | 4609 | 9878 | 5269 saved |
| Prompt tokens (`estimateTokensAccurate`) | 1319 | 2821 | 1502 saved (53.2%) |
| Files | 2 of 3 | 3 of 3 | 1 omitted |
| Lines | 14 of 209 | 209 of 209 | 14 selected |
| Source bytes | 422 of 5968 | 5968 | 422 selected |

Fixture: the `shop` profile and `SHOP_FILES` in `tests/workflow/helpers.ts`
(three tracked source files plus a tracked check script), goal
`Fix calculateTotal rounding in the price module`, lexical selection with
default options. Numbers are asserted in `tests/workflow/packing.test.ts`.

When selection falls back to whole files, source bytes equal the baseline and
saved percent is near zero (small header wording differences can make it
slightly negative or positive). When the selection is empty, no source blocks
are sent and almost the whole baseline source payload is saved.

Caps: goal default 16 KiB, prompt default 1 MiB (`PACKET_LIMITS`). Exceeding a cap
throws `WorkPacketError` (`GOAL_TOO_LARGE`, `PROMPT_TOO_LARGE`) with the actual
and limit sizes. Invalid options throw `INVALID_OPTION`; a precomputed selection
outside the allowlist or with malformed chunks/paths/line ranges throws
`INVALID_SELECTION`.

## Brief summary and keys

`buildBriefSummary` in `src/workflow/summary.ts` projects a packet plus an
optional outcome into a bounded object: profile, goal preview (80 chars,
control-free including U+0085/U+2028/U+2029), result (`ok`/`failed`/`pending`),
one-line failure preview (120
chars), strategy, file/line counts, token savings, check statuses, normalized
usage (non-negative integers only; unknown fields become `null`), and keys.
`formatBriefSummaryLines` renders compact lines; `formatBriefSummary` joins them
into one `·`-separated line. Source text and raw check logs never appear.

Keys (`packet`, `reuse`, `resume`), each 64 hex chars:

- `packet`: SHA-256 of the exact prompt text.
- `reuse`: SHA-256 over the packet format, profile path/hash, goal hash, checks
  digest, patch schema hash, and prompt hash. Identical inputs can reuse the
  packet verbatim.
- `resume`: SHA-256 over the packet format, profile path/hash, goal hash, and
  checks digest, independent of the exact context selection. A resumed run
  keeps its identity if files drift; comparing `reuse` detects that drift.

## Error handling

- `WorkProfileValidationError` carries `issues[]` with `{ code, path, message }`;
  `message` joins them as `Invalid work profile "<label>": <path>: <message>; ...`.
  Labels fall back to the profile path when parsing fails.
- `WorkPacketError` carries a single `code` (`EMPTY_GOAL`, `GOAL_TOO_LARGE`,
  `PROMPT_TOO_LARGE`, `INVALID_SELECTION`, `INVALID_OPTION`).
- Messages never include file source or secrets; they name the offending path,
  field, check, limit, and actual value.

## Tests

- `tests/workflow/profile-schema.test.ts`: strict JSON parser edge cases
  (duplicates, escapes, `__proto__`, nesting, syntax errors), path safety,
  schema bounds, semantic validation, frozen check paths.
- `tests/workflow/profile-validation.test.ts`: real git worktree fixtures for
  tracked/untracked/missing/symlink files, symlinked parents, create-path rules,
  case collisions, self-edit, hidden profile paths, frozen paths, executable
  modes, hash stability, snapshot parsing.
- `tests/workflow/selection.test.ts`: goal terms, minimality, exact slices and
  CRLF, determinism, `maxFiles`, context clamping, whole-file/low-confidence/
  empty fallbacks, missing/empty/unsafe omission, index-assisted selection,
  index error fallback, whole-profile baseline.
- `tests/workflow/packing.test.ts`: prompt sections, delimiter wrapping and
  boundary escalation, CRLF preservation, determinism across calls and repos,
  stable prefix, key derivation and reuse/resume behaviour, patch schema,
  before/after stats, fallback/empty packets, all error codes and option checks.
- `tests/workflow/summary.test.ts`: previews, usage normalization, check
  statuses, failure sanitization, formatting, key display, absence of source
  text.
- `tests/workflow/helpers.ts`: repo/profile fixtures and typed error catchers.

## Risks and limits

- Selection is lexical and file-scoped by design. It is deterministic and cheap
  but not semantic: synonyms, cross-file data flow, and type errors are not
  inferred. Supplying a `Store` improves localization via symbol hits only for
  terms that match indexed symbol text; otherwise the lexical scan applies.
- The byte/token comparison uses the calibrated estimator, not a tokenizer, and
  includes the fixed instructions and schema, so savings percentages are
  prompt-relative, not a guarantee of provider billing.
- Whole-file fallback intentionally sends the full profile when it fits
  `maxFiles` and `maxSelectedBytes`; when the whole-file total exceeds the byte
  cap it returns an empty budget fallback instead. Callers should inspect
  `selection.fallback` before claiming token savings.
- Frozen-path detection is token-based: a check that loads a file through a
  variable or dynamic path is not recognized. Reviewers should keep checks
  literal.
- Validation is performed at load time and selection re-checks symlinks and
  realpath confinement, but any later write/enforce step is responsible for its
  own race-safe confinement (for example clone isolation).
- Windows-style case collisions and executable-bit modes are validated from git
  index metadata; filesystem case sensitivity determines whether a real file
  exists at a differently-cased path.
- The module is not yet wired into CLI, MCP tools, or hooks; it is the
  deterministic core and its tests.
