---
noindex: true
---

# Zodchi integration spec — verification, roles, and token economics

Date: 2026-12-23. trace-mcp baseline: `3.48.1` at `944b0019` (this repo).
Research target: `Inkasor/zodchi` `v1.0.15`, commit `bd5dc0a6` (released 2026-12-14).

This document is analysis and a delivery spec only. No product code changes accompany it.
Where a claim is documented by Zodchi rather than independently verified here, it is labelled
**documented**; where the source was read, **implemented**; where it is marketing prose **claim**.
Zodchi-relative file citations are written `zodchi:path` so they stay distinct from trace-mcp
paths; unmarked paths refer to this repository.

---

## TL;DR

- Zodchi's value is not the model call. It is the **verification contract around the call**:
  a tracked profile restricts editable files and names the checks; `--prove` requires a named
  check to be **red before** and green after; `--regression` requires a green baseline and a
  forced independent review; edits and checks run in a disposable `git clone --no-local
  --no-hardlinks`; a write only lands through an explicit, locked, tree-verified commit; every
  step leaves a hash-addressed receipt that can be resumed, inspected, or priced.
- Zodchi's headline number is a **single-run anecdote**: 84,170 → 7,771 input tokens
  (−90.8%), 22.0¢ → 7.6¢ (2.9×), 12/12 checks both arms, GPT-6.3 Astra (medium), one task,
  one run per arm. Arithmetic matches its stated rates; no raw logs, task file, commit hash,
  or benchmark scripts are in the repo.
- By contrast trace-mcp's published context work is reproducible and loss-published:
  median **13,595 → 1,732 input tokens per PR (−86.9%)** across 60 merged PRs in 6 repos,
  and **67.4%** response-token reduction over 18,329 weighted calls (23 tools with baselines,
  4 cost more, 2 overhead tools). It has 183 tools, 81 languages, 91 framework integrations,
  and 1,257 TypeScript test files — but **no proof/regression execution gate, isolated clone
  runner, planner/writer/reviewer orchestration, or per-role receipt/usage loop**.
- Zodchi is young and concentrated: 41 stars, 6 forks, 1 contributor (463 commits), 107
  releases in under four months, 1 open issue; engine 5,254 LOC, gateway 4,066 LOC,
  acceptance 16,341 LOC (74 Rust files, 369 frozen `.case` snapshots, 42 gateway tests).
  Windows-first install; macOS PKG is unsigned/unnotarised; no sandbox claim and several
  explicit privacy caveats (unencrypted job storage, retention only on new jobs).
- Recommendation: **adopt the verification contract and receipts; beat Zodchi on context
  selection, risk-based review, reliability/privacy, and evidence discipline.** Do not copy
  its whole-file prompt dumping, filename-regex review trigger, unencrypted prompt/job
  persistence, or single-sample marketing. The priority sequence is P0 proof/isolation/land +
  receipts, then P1 role orchestration with graph-selected context, then P2 benchmark and
  subscription adapters.

---

## 1. What Zodchi is and how it is put together

Zodchi is a Rust + Node.js local assistant for Codex and Claude Code. It does not replace the
host agent: the host agent owns the goal, trust decision, and merge decision; Zodchi selects
files, asks a model for a strict JSON patch, applies it in an isolated clone, runs profile
checks, optionally asks a second model to review, and saves a receipt.

| Component | Location | Role |
|---|---|---|
| Engine | `engine/src` (7 Rust files, 5,254 LOC) | Local controller/journal, workspace and process ports; zero third-party crates; built from repo root with `--locked --offline` |
| Gateway | `gateway/src` (14 Rust files, 4,066 LOC) | Long-running provider jobs via local `codex` app-server or `claude` CLI; role resolution, job store, queue slots, Decisions API |
| Scripts | `scripts/*.mjs` (63 files, 9,257 LOC with PS/shell) | Node 24 orchestration: profiles, patch validation, clone/land, receipts, reports, skills |
| Acceptance | `cases/acceptance/src` (74 `.rs`, 16,341 LOC) | Rust E2E scenarios (417 `lab::scenario` blocks, contract IDs 1–647), real CLI in disposable repos |
| Frozen cases | `cases/base` (369 `.case` files) | SHA-256-frozen observable CLI snapshots in `config/frames.json` |
| Roles | `roles/*.json`, `roles/text.md` | Gateway role definitions (`text.json` expert Terra medium; `decisions.json` Luna) |
| Plugin/skill | `plugins/zodchi` | One read-only skill `zodchi-brief`; Claude and Codex manifests; no message hooks |
| Config/examples | `config/*.json` | Profiles (`engine`, `gateway`, `project-tools`), defaults (`project-defaults.json`), frames |

The shipped `project *` workflow in 1.0.15 is driven by the Node scripts
(`zodchi:scripts/cycle.mjs`, `project-cycle.mjs`, `project-staged.mjs`). The native `engine/` controller
is used by direct `start`/`resume`/`status`/`retry` commands and the engine gate, not by
`project work`.

### Command surface (installed `zodchi` / `zodchi.ps1`, or `node scripts/cycle.mjs project`)

| Command | Model calls | What it does |
|---|---|---|
| `project guide [PROFILE]` | none | Read-only orientation: version, preset/roles, profile status (`selected`/`draft`/`choose`/`unknown`), missing tools, suggested task, latest 5 sessions, `next`, and ready-made `commands.detail`/`inspect`/`report`. Filters control characters, absolute paths, parent refs. Does not write, run checks, or grant trust. |
| `onboard` / `project onboard` | none | Detailed onboarding; detects project type and proposes a draft profile (`suggestedProfile`), including linked tests (up to 8, 120 s timeout) when `npm test` patterns match. Draft is never runnable until tracked in Git. |
| `project check PROFILE` | none | Runs the profile's checks in a fresh isolated clone; writes a receipt. |
| `project apply PROFILE PATCH [--with PATCH]... [--commit]` | none | Validates and applies a ready literal patch in a clone; dry-run by default; `--with` joins 2–8 non-overlapping patches (total ≤1 MiB) into one clone/one check run. |
| `project run PROFILE GOAL [--retry KEY] [--commit \| --save-patch OUT]` | one `text` call | Single-author path: sends goal + all profile files to one writer, applies/checks in clone, optionally saves patch or commits. `--retry` replays a failed run receipt once. |
| `project work PROFILE\|auto GOAL (--prove CHECK \| --regression) [--trust-here] [--review] [--adaptive] [--manual] [--brief] [--test-file PATH] [--resume UUID [--commit \| --approve-test SHA256]] [--stop-after plan\|write\|review]` | plan/write/review | Main loop: baseline evidence, optional plan, scoped write, checks, risk/explicit/regression review, bounded repair, explicit landing. |
| `project staged PROFILE GOAL [--resume UUID] [--stop-after plan\|write\|review] [--commit]` | plan/write/review | Previous compatible staging loop; resume stages explicitly. |
| `project preset` | none | Prints role selection source and per-role provider/model/effort. |
| `project history [UUID [--patch]]` | none | Read-only list/detail of staged sessions and check/apply/run receipts; `--patch` prints saved patch source. Short 8-hex IDs only when unambiguous. |
| `project report ID` | none | Local JSON usage/cost summary; emits no network request. |
| `project skills sync codex\|claude` | none | Updates the installed local client skill via the client's own plugin command. |

Trust details: every project command requires cwd to be the real Git top-level, a clean
working tree, unchanged HEAD, no in-progress merge/reverse/rebase/bisect/sequencer, no
redirected `GIT_*` environment variables, and either `Z3_TRUSTED_ROOT` equal to cwd or the
one-process `--trust-here` flag. `--trust-here` is accepted only once and never replaces an
existing trusted root. Profiles must be tracked by Git, regular files without links, ≤64 KiB,
and cannot list themselves as editable.

---

## 2. Mechanics that save tokens or improve quality

### 2.1 Profile and context selection

A profile is a strict, tracked JSON document (duplicate keys rejected) shaped as:

```json
{
  "version": 1,
  "name": "shop",
  "files": ["price.mjs"],
  "create": ["src/total.mjs"],
  "tools": {"build": "node"},
  "purpose": "One sentence shown at the start of every model request",
  "checks": [
    {"name": "delivery", "slot": "build", "argv": ["node", "check.mjs"], "timeoutMs": 10000}
  ]
}
```

Hard bounds enforced by `zodchi:scripts/project-profile.mjs`:

| Field | Bound / rule |
|---|---|
| Profile size | ≤64 KiB UTF-8; strict JSON; no duplicate keys; unknown keys rejected |
| `name` | `^[a-z][a-z0-9-]{0,63}$` |
| `files` | 1–64 repo-relative paths; must be tracked regular files (mode 100644/100755, stage 0); no symlinks; case-insensitive uniqueness |
| `create` | 0–64 paths; absent from index and disk; parent directories tracked/real; not gitignored; case-insensitive uniqueness; one write only |
| `checks` | 1–16 checks; unique names `^[a-z0-9][a-z0-9-]{0,63}$`; `argv` 1–64 non-empty strings ≤1000 chars, no NUL; `argv[0]` bare executable name; `timeoutMs` integer 1000–1,800,000 |
| `tools` | optional slots `build`, `format`, `analysis`, `lint`, `lsp`, `test` mapped to catalog ids; every chosen slot except `lsp` needs a matching check |
| Paths | Unicode letters/numbers/marks plus `_ . -` and inner spaces, ≤240 chars; rejects control chars, `.git`, Windows device names, leading/trailing dot/space |
| Self-protection | Profile may not edit itself; check argv paths are "frozen" — a planner scope may not include a file named literally in a check command (prevents test/check rewriting) |

**What is sent to the model** (`project run`, `zodchi:scripts/project-author.mjs`):
purpose line (if present) + fixed instruction + schema + goal text + **full LF-normalised text
of every `profile.files` entry** + allowed `create` paths. Optional LSP path sends up to 40
`documentSymbol` names (≤200 chars each) from the first suitable source file. Request is capped
at 1 MiB; prompt is written `0600` to a temp directory outside the repo and deleted after the
call.

**What `project work` changes about context selection** (`zodchi:scripts/project-staged.mjs`,
`project-work.mjs`):

1. Baseline runs first. The planner receives the goal, baseline check names/codes (never raw
   logs), previous failure feedback if any, and a proposed test if `--test-file` is used.
2. Planner returns strict JSON `{steps: string[], files: string[], create: string[], risk: bool}`
   (plus `test` when requested). `files` and `create` must be subsets of the profile and are
   re-validated in the clone. `steps` are non-empty strings.
3. Writer runs with a **narrowed profile scope**: only the planner-selected `files`/`create`.
   That scope is validated again in the clone (`restrictScope`), and a file named literally in a
   check command or a test-named path cannot be added by scope.
4. Reviewer gets the profile files (narrowed to the plan scope in adaptive mode) plus the
   plan, patch, and check results.

**Adaptive shortcut** (`--adaptive` in `project-work.mjs`): skip the planner only when all hold:
named proof check; baseline is red on exactly that check; no prior failure/veto; no `testFile`;
`profile.create` empty; 1–3 files; total source bytes ≤16 KiB; goal ≤4 KiB; no sensitive path.
One file → author only (`single`); 2–3 files → author + forced review (`fast`), and `risk:true`
is set so a failed adaptive attempt always escalates to review.

Limits of this design: context selection is still file-level. The planner reads all allowed
files and the writer gets whole selected files; there is no symbol/line/edge selection,
no token accounting inside prompts, no graph-aware tests/impact selection, and no language
awareness beyond optional LSP names. Its strength is determinism: allowlist, strict schema,
and hard byte caps beat best-effort retrieval for small repos.

### 2.2 Planner → writer → reviewer roles

Role resolution precedence (`zodchi:scripts/project-role.mjs`):

1. Explicit triple `Z3_PROVIDER`/`Z3_MODEL`/`Z3_EFFORT`, **or** `ZODCHI_WORKFLOW` +
   `ZODCHI_PRESET` (never mixed; workflow file must be absolute and existing, preset must match
   `^[a-z][a-z0-9_]*$`; preset must define plan/write/review; model ids restricted).
2. Personal `project-preset.json` outside the project (`ZODCHI_HOME`, default `~/.zodchi`),
   containing exactly `plan`, `write`, `review` with `provider`, `model`, `effort`.
3. Public defaults in `zodchi:scripts/project-defaults.json`.

| Role | Default model | Effort |
|---|---|---|
| `plan` | `gpt-6.3-astra` | `high` |
| `write` | `gpt-6.1-terra` | `medium` |
| `review` | `gpt-6.3-astra` | `high` |

Allowed providers are `codex` and `claude`; efforts differ by provider (`codex`: none/low/
medium/high/xhigh/max/ultra/persistent; `claude`: low/medium/high/xhigh/max). `persistent` is
validated against the installed Codex client via `model/list` and rejected before
`turn/start` if the requested model/returns disagree. Claude names in a Codex role and
Codex-only settings are rejected.

Writer prompt contract:
- Fixed first lines and schema `{"edits":[{"file","old","new"}]}`; strict JSON only.
- Sources and prior feedback are explicitly labelled untrusted data, not instructions.
- Edit `old` is a non-empty literal occurring exactly once in the LF-normalised file at apply
  time; `new` is the replacement; new files take one edit with empty `old` and full content.
- All edits are validated before the first write; unchanged edits, non-unique `old`, missing
  files, forbidden paths or creation of an existing file fail before mutation.

Review policy (`zodchi:scripts/project-work.mjs`): review is mandatory when `--review` or
`--regression` is set, when planner sets `risk:true`, or when `paths`/`files`/`create` is
non-list or matches sensitive names: `.github`, `gateway`, `release`, `install`, `update`,
`credential`, `auth`, `secret`, `security`, `profile`, `config`, `workflow`, migrations,
lockfiles (`package-lock.json`, `npm-shrinkwrap.json`, `pnpm-lock.yaml`, `bun.lockb`,
`go.sum`, `*.lock`). Otherwise review is skipped and the run records `skippedReview: true`.
Reviewer returns `{approved: boolean, findings: string[]}` from a separate gateway call
(1–50 findings, each ≤2000 chars; `approved` must equal `findings.length===0`). A veto blocks
commit and, in work mode, discards the rejected attempt and replans with findings as feedback
(subject to attempt limit; a test proposal cannot be changed after a veto).

What this buys: the writer never decides whether it passed, the reviewer sees checks and the
plan/patch, and a failed review cannot silently land. The weakness is that the review trigger
is a filename regex plus an unmodelled boolean `risk`; trace-mcp already has stronger static
signals (see §5 and Q-08).

### 2.3 Isolated clone verification and landing

Implemented in `zodchi:scripts/project-git.mjs`, `project-patch.mjs`, `project-cycle.mjs`:

1. **Preconditions** — absolute real repo root; clean `git status --porcelain -z` including
   untracked files; HEAD committed and unchanged; no in-progress Git operation; no redirected
   Git env vars; temp dir outside repo; profile tracked and unchanged; guarded create paths
   absent in both original and clone.
2. **Clone** — `git clone --no-local --no-hardlinks --quiet --no-recurse-submodules
   -c core.autocrlf=false -c core.eol=lf <root> <temp>/clone`, then `git remote remove origin`;
   verify clone HEAD == base and clone is clean; re-verify original HEAD and clean state.
   This is deliberately not a linked worktree: the clone has its own `.git` objects and refs,
   so a check cannot move the original branch or reuse a shared object store.
3. **Check execution** (`runChecks`) — cwd is the clone; environment is an allowlist (`PATH`,
   `PATHEXT`, `SystemRoot`, `SystemDrive`, `windir`, `ComSpec`, `TEMP/TMP/TMPDIR`, home dirs,
   `ProgramFiles*`, `NUMBER_OF_PROCESSORS`, `PROCESSOR_ARCHITECTURE`, cargo/rustup variables,
   `INCLUDE/LIB/LIBPATH`), plus `CARGO_TARGET_DIR` pointing at a disposable temp dir,
   `CARGO_TERM_COLOR=never`, `CARGO_NET_OFFLINE=true`. No shell (`shell:false`), SIGKILL on
   timeout, stdout/stderr capped (check tail 4,000 chars per stream). Check rows keep only
   `{name, slot?, ms, code}`; raw output never enters receipts or state.
4. **Integrity snapshots** — before and after checks compare HEAD, `git status -z` (untracked
   included), tracked-file hashes, and hashes of guarded create paths. A check that mutates the
   candidate (or a path it was told is read-only) fails the run with phase `integrity`; the
   same snapshot protects navigation (`documentSymbol`) and dependency restore.
5. **Landing** — only under an exclusive `land.lock` inside the receipt store. Dry-run returns
   `commit: null` and re-verifies the original is unchanged. A commit:
   - re-verifies source clean and at base;
   - stages exactly the verified changed paths in the clone and creates a binary patch with
     `--full-index --no-renames --no-ext-diff --no-textconv --unified=3`;
   - `git apply --index --whitespace=nowarn --check` in the original first;
   - refuses paths marked assume-unchanged/skip-worktree;
   - applies, verifies `write-tree` equals the clone's verified tree, verifies status shows
     exactly `M`/`A` for the expected paths, and no Git operation is in progress;
   - commits only those literal paths with message `Apply verified project patch`;
   - verifies new commit parent == base, commit tree == verified tree, branch/head unchanged;
   - if a failure happens after apply, reports the observed state without automatic rollback
     (`no rollback was done, review the original manually`).
6. **Cleanup** — temp holder ownership is checked by `(dev, ino)` before removing only `clone`
   and `author`; cleanup failure is reported (`cleanup:false`), and a failure after a successful
   commit can leave `commit` and `headMoved:true` in the receipt. `land.lock` must not be
   removed manually while any cycle may be running.

Not a sandbox: checks and Claude/Codex jobs run with the user's privileges; there is no OS
isolation, network namespace, or filesystem jail. Docs say this repeatedly
(`zodchi:docs/verify.md`, `zodchi:docs/privacy.md`). Any check command can read or modify anything the user
can. The clone protects the working tree, index, and branch from accidental writes—not data
from a hostile profile.

Optional dependency restore (`Z3_PROJECT_DEPS=npm|pnpm`) is opt-in: single tracked lockfile,
tracked `package.json`, no `.npmrc`, ignored `node_modules` absent from clone, manager located
inside the trusted Node install (not project path), install runs in the clone with
`--offline --ignore-scripts` and no user/global npmrc/pnpmfile, 10-minute limit, no manager
output shown; failure or source mutation aborts. It still is not network/sandbox isolation.

### 2.4 Proof, regression, and proposed-test approval

`--prove CHECK` and `--regression` are mutually exclusive and one is required in `project work`.

Baseline rule (`baselineFor` in `project-work.mjs`):
- Run `project check PROFILE` **before editing** in a clone.
- If the baseline **passes**: `--prove` is refused (`baseline checks pass; nothing to prove,
  use --regression for a regression goal`); `--regression` is accepted and recorded
  `kind:'regression'`.
- If the baseline **fails**: `--regression` is refused (`baseline checks fail; regression mode
  requires a passing baseline`); `--prove` must equal the **name of the first failed check**.
- Evidence quality: that first failed check's code must be an integer `1..125`. `null`
  (timeout/signal/spawn failure), `126`/`127` (not run), and `128..255` (shell signal/fatal) are
  rejected as non-evidence. Any 1–125 is accepted as evidence even from a broken runner.
- Only names and integer codes are retained; messages/logs are not.

Proposed tests (`--test-file PATH --prove CHECK`, `project-proof.mjs`):
- Paths must be tracked or new under `tests/`, `checks/`, or `cases/`; not in the editable
  profile/create set; not reserved names (`build.rs`, `package.json`, `cargo.toml`,
  `conftest.py`, `sitecustomize.py`, executables/dynamic libs).
- Existing test source must be single-link ≤128 KiB, valid UTF-8, no mixed newline or NUL.
- Planner returns `test.code` ≤32 KiB well-formed Unicode, no NUL/CR. Planner output is frozen
  into `sha256(JSON.stringify([1, key, base, profilePath, profileHash, goalHash, check, path,
  create, beforeHash, code]))`.
- No execution until a lead repeats with `--resume UUID --approve-test SHA256`; approval binds
  to the exact code, path, check, base, profile, goal, and prior file hash. Approved tests are
  installed under a distinct single-file allowlist; the writer's permissions are never expanded.
- Correct order: original checks pass without the new test → test is added and `prove` must
  fail → writer fixes the product with the test immutable → commit repeats checks and includes
  the test and product change in one commit. Changing the approved test requires a new package.

Why this improves quality: it blocks the common failure mode of "writer wrote a test that
asserts its own bug" and "writer edited the check to pass". The cost is a second model call and
a strict path boundary; the risk is that an approved test still executes model-authored code
with user privileges (see §7).

### 2.5 Bounded retries and repair

Two distinct mechanisms:

**`project work` author loop** (`LIMIT = 3` in `project-attempt.mjs`):
- Attempts count write calls only; each attempt is recorded.
- Automatic correction is offered only after phase `edit` (literal patch did not apply) or
  phase `checks` where **exactly one** check failed with integer code `1..125`, and only when
  cleanup completed and the gateway actually ran.
- Feedback includes only `{phase, checks:[{name,code}], previous?: patch}`; `previous` is
  included only if the patch JSON is ≤8 KiB. No raw check output, no environment, no secrets.
- The planner's plan and frozen test stay unchanged across retries. After 3 attempts, the run
  refuses (`author attempt limit reached, start a new package`) and `nextAction` becomes
  `attempt-limit`.
- `--manual` disables automatic correction; after a failure the next resume re-plans with the
  failure names/codes instead of repairing the same plan, and the attempt-limit gate is
  bypassed for manual author writes. Incompatible with `--adaptive` and `--test-file`.
- A reviewer veto discards the rejected attempt and re-plans with findings as feedback while
  attempts remain; a declared test cannot be changed after a veto.
- Gateway errors stop automatic repair: categories `auth`, `limits`, `timeout`, `provider`,
  `unavailable`, `running`, `oversized-prompt`, `schema`, `sources`, `missing-gateway`,
  `missing-roles`, `invalid-role` are mapped to fixed safe messages; raw stderr is not echoed.
  Exit `3` means the job is still running and is not treated as success or retried.
- Adaptive escalation: if a `fast` (2–3 file) adaptive route fails on edit/checks, `risk:true` is
  forced so the next attempt gets an independent review.

**`project run --retry KEY`** (`project-retry.mjs`):
- An explicit one-shot retry of a failed `run` receipt. Reads the receipt read-only with
  exact key format, `O_NOFOLLOW`, ≤1 MiB, dev/ino re-check, and requires same mode `run`,
  `ok:false`, phase `checks`, failure `checks`, same base, profileHash, goalHash, and model.
- New goal text is the old goal plus `This is an explicit retry` and the failed check names and
  codes as untrusted JSON; no previous patch or raw logs.
- `project run` itself never automatic-retries a gateway failure; a nonzero exit after
  `--commit` does not prove no commit happened—callers must inspect `commit`/`headMoved`.

### 2.6 Receipts, history, state, and resume

Two stores, both local and outside the model:

1. **Per-run receipts** (`project-cycle.mjs`): `<absolute-git-dir>/zodchi-project/<key>.json`,
   key = base36 timestamp + hyphen + UUID, file mode `0600`, written atomically via temp file +
   rename (`tmp` also `0600`), and updated after each phase. Representative fields:

   ```json
   {
     "version": 1, "key": "…", "mode": "work", "phase": "done",
     "profile": "shop", "profileHash": "…", "base": "…", "goalHash": "…",
     "model": "codex|gpt-6.1-terra|medium", "called": true,
     "checks": [{"name": "delivery", "slot": "build", "ms": 41, "code": 0}],
     "slots": {}, "tools": [], "files": [{"file": "price.mjs", "before": "…", "after": "…"}],
     "commit": null, "failure": null, "headMoved": false, "cleanup": true,
     "proofHash": "…", "patchHash": "…", "retryOf": null,
     "usage": {"inputTokens": 7771, "outputTokens": 343, "cachedInputTokens": 0},
     "timing": {"prepareMs": 12, "checksMs": 31, "cleanupMs": 1, "elapsedMs": 70},
     "ok": true
   }
   ```

   Notably absent from receipts: goal text, patch text, source text, raw tool output. Patch
   text exists in the separate saved patch file (explicit `--save-patch`, `0600`, outside repo)
   or in the staged state directory. `project history --patch` prints that saved patch only on
   explicit request.

2. **Resumable staged state** (`project-staged.mjs`, `project-state.mjs`): under
   `$ZODCHI_HOME` (default `~/.zodchi`), `project-staged/<sha256(root).slice(0,16)>/`. A state
   file contains `identity` (base, profile path/hash, goalHash, role triplets, work options),
   `data` (plan, write `{file, patchHash, receipt}`, review, test and approval hash, baseline,
   original baseline, attempts, events, failures, correction, job status/usage, commit,
   apply checks), and a SHA-256 checksum over canonicalised `[identity, data]`. Writes are
   `0600`; locks are monotonically numbered `lock.N` created via hard link with `{pid,
   hostname}`; takeover only when the holder is on the same host and its PID is dead.

History/status:
- `project history` lists sessions (up to 50) and receipts (up to 20); accepts full UUID or
  unambiguous 8-hex prefix; detail projects to known fields; `--patch` prints source.
- `nextAction` is a state machine: `plan` → `write` → (`transfer` or `review`) → `approve-test`
  / `fix-and-resume` / `attempt-limit` / `rejected` / `commit (--commit)` / `none`. A cancelled
  session reports `none`.
- Resume requires the original arguments, matching base/profile/goal/role hashes and an intact
  patch checksum; a changed goal requires a new package. `--stop-after plan|write|review`
  pauses at those boundaries; `--commit` is valid only with `--resume` and no `--stop-after`.
- Staged legacy snapshots without `events` remain readable but `project report` marks counts
  incomplete rather than summing a partial count.

Retention and lifecycle are the weak spot: completed job payloads are documented to be removed
only when a **new** job is sent and only if older than 7 days (no prune/retention code was
found in `gateway/src` in this snapshot); absent new traffic there is no purge, and
incomplete/unknown jobs can remain indefinitely. There is no single-job delete command.
Receipts live in the project's Git metadata and staged states live under `~/.zodchi` without
a documented retention policy.

### 2.7 Usage and cost report

`project report ID` (`project-report.mjs`) reads the saved staged session or receipt and
emits JSON without running checks or contacting models. It is deliberately a **projection**:
events are mapped into fixed allowed enums, counts must be non-negative safe integers, roles
models/efforts are allow-listed, unknown values become `null`.

Fields: `reportVersion`, `readerVersion` (producer version of the reading program), `os`,
`arch`, `node`, then `summary`: `scope:'saved-snapshot'`, `mode`, `stage`, `review`, `checks
{passed,total}`, `roles[plan|write|review]`, `totals`, and `extra`: `modelCalls`, `attempts`,
`accepted`, `transferred`, `timing {prepareMs, checksMs, cleanupMs, elapsedMs, dependenciesMs}`,
`events`, `repeatCalls`, `activeMs`, `estimate {basis, currency, roles, total}`.

Token normalisation:
- `inputTokens` includes cache reads; `cachedInputTokens` is the read share; `uncachedInputTokens`
  is `inputTokens - cachedInputTokens`; `cacheCreationInputTokens` tracked separately;
  `outputTokens` separate; `cacheHitPercent` rounded to 2 decimals over total input.
- Codex input is treated as already including cache reads/writes (`total = raw`).
  Claude input excludes cache reads/writes (`total = raw + read + writes`).
- Timing per role uses gateway `finishedAt - startedAt` in ms; `null` when missing.
- `attempts` = number of write events; `repeatCalls` = sum over roles of `max(calls-1, 0)`;
  `activeMs` sums event durations (no pauses).

Estimate rules (basis `standard-api-2026-12-14`, USD, integer arithmetic):
- Prices in USD cents per 1M tokens, ordered `[normal input, cache read, cache write, output]`:
  `codex/gpt-6.3-astra [800,40,1000,4000]`, `codex/gpt-6.1-terra [100,5,125,500]`,
  `claude/opus` and `claude-opus-5-5 [400,20,500,2000]`,
  `claude/sonnet` and `claude-sonnet-5-5 [200,10,250,1000]`,
  `claude/fable` and `claude-fable-5-2 [800,20,1000,4000]`.
- Codex calls above 272,000 input tokens use long-context multipliers `[4,4,4,3]` versus
  short `[2,2,2,2]` (the table is doubled for integer arithmetic): input, cache-read, and
  cache-write rates are doubled, output is ×1.5. Claude uses short rates.
- If any token field, model, or price is unknown/incomplete, the role estimate is `null` and an
  incomplete event invalidates complete-dependent totals. No subscription allowance, invoice, or
  lead-chat spend is measured. `estimate` is an API-rate reference, never a bill.
- `repeatCalls` counts repeat calls inside roles; it is not a retry count—`attempts` is.

### 2.8 Client skills and onboarding

- `plugins/zodchi` ships **one skill** (`zodchi-brief`), read-only in intent, packaged for both
  Claude Code (`.claude-plugin`) and Codex (`.codex-plugin`), plus a local marketplace manifest
  (`zodchi-local`). The plugin does not install the CLI and does not install message hooks
  (documented explicitly).
- The skill tells the host agent: one `project guide` call in a trusted install; read
  `history`/`next`; show `onboard.suggestedProfile`; use `commands.detail`/`inspect`/`report`
  from guide; use full `key` for `--resume`; read-only acquaintance; do not imply trust;
  approve tests only after reading code/path/SHA; keep full history, patches, logs, chat local.
- `zodchi:scripts/brief.mjs` is an optional fallback: if `~/.zodchi/brief/local.mjs` exists it runs
  that; otherwise it prints JSON with real root path, detected markers, installation path and
  the command offer, and explicitly `projectCodeExecuted:false`. Output may contain local paths
  and is called out in privacy docs.
- `project guide` returns ready-made commands so the agent does not invent flags:
  `commands.preset`, `onboard`, `history`, `report`, `detail`, `inspect` (with `--patch`),
  `work` templates, `retry`. Output is filtered against control characters, absolute paths, and
  parent traversal (`UNSAFE` regex and 300-char cap); the docs say this filter is not a complete
  audit.
- Installed Windows flow: `install.ps1 -Client codex|claude` downloads and verifies a pinned
  archive, extracts under `%LOCALAPPDATA%\Zodchi`, registers the plugin for the chosen client,
  and by default adds a per-user scheduled update at logon and daily 12:00. `project skills
  sync` refreshes the enabled local plugin; `skill-clients.json` tracks registered clients.
  macOS/Linux have no scheduled skill update; users build locally or install packages, then run
  `project skills sync` manually after updates. The macOS PKG is unsigned and not notarised.

### 2.9 Gateway: the local subscription bridge

`zodchi-gateway` is a separate Rust process speaking a small JSON CLI:

- `run --context DIR --key KEY --role ROLE --prompt FILE [--provider codex|claude] [--model M]
  [--effort E] [--questions FILE] [--image FILE]... [--wait-sec N] [--answer] [--paid]`.
  Prompt ≤1 MiB; images ≤8, PNG/JPEG/WebP, each ≤20 MiB; wait default 540 s, max 3,600 s.
  Exit `0` success, `3` still running, `2` error; `--answer` prints only the answer text.
- `work --context DIR --key KEY` is the internal worker; `status --context DIR --key KEY`
  reads a job record and exits 0 iff reading succeeded (job status inside: queued/running/
  succeeded/failed/unknown).
- Keys are scoped per project context. Same key + same request reuses the stored job without a
  second model call; same key + different request is rejected; different project contexts are
  isolated. Jobs store `job.json`, `final.json`, and a worker lock; stale/unfinished jobs are
  reconciled to `failed` or `unknown` (an unknown outcome must not be retried automatically).
- Concurrency: optional `maxParallelJobs` in `$ZODCHI_HOME/config.json` (0/absent = unlimited),
  enforced across gateway processes with lock files in `$ZODCHI_HOME/slots`.
- Role lookup order: `<context>/.zodchi/roles`, `<context>/.codex/gateway`, then `ZODCHI_ROLES`
  or bundled role dir matched to `release.json` checksums. Repo roles override; `extends`
  inherits one installed shared role; frames/instructions concatenate; `.zodchi/facts.md`
  (or `.codex/gateway/facts.md`) is appended to every role. Role rules: expert mode only,
  `fast` false/absent, kind `text|image|decisions`, instructions ≤64 KiB, output schema only for
  text ≤64 KiB, `timeoutMin` default 30 max 60, `webSearch` true only for text (and requires
  read-only sandbox), questions 1–400 of type predicate/choice/score ≤1 MiB.
- Codex path: uses the local Codex app-server; thread is ephemeral and read-only in an empty
  directory, no shell/tools/MCP/approvals, `approvalPolicy:"never"`, `sandbox:"read-only"`,
  read-only verified on `thread/start`, model/effort verified on `model/list` for persistent.
- Claude path: requires explicit `claudeExperts:true` or `claude:true` in `flow.json`; native
  `claude` binary; `claude auth status --json` must report `loggedIn:true`,
  `authMethod:"claude.ai"`, `apiProvider:"firstParty"` or absent. Env to the child is scrubbed
  of `ANTHROPIC_*`, `CLAUDE_CODE_USE_*`, `AWS_BEARER_TOKEN*`, `ZODCHI_FLOW_*`, `CLAUDECODE`,
  `CLAUDE_CODE_ENTRYPOINT`, and any name containing `API_KEY`/`APIKEY`/`TOKEN`/`SECRET`/
  `PASSWORD` (one explicit exception: `CLAUDE_CODE_OAUTH_TOKEN` is preserved but auth check
  still required). Each call gets a fresh temp dir with `settings.json`
  `{"disableAllHooks":true,"fastMode":false}` and is launched with `--safe-mode
  --strict-mcp-config --disable-slash-commands --no-session-persistence --tools ""` and a fixed
  system prompt; prompt goes via stdin, output capped 4 MiB, timeout capped 540 s in `once`
  mode; `once` supports only Claude and has no retries/sessions/queue/idempotency.
- Decisions role: explicit `--paid`, OpenAI API key from OS keychain or `OPENAI_API_KEY`
  (format validated, never in argv/env of curl), system curl with stdin key and no redirects/
  proxy config, request ≤8 MiB, model `gpt-6-luna`, no effort.

---

## 3. Evidence and claims audit

| Claim | Source | Assessment |
|---|---|---|
| 84,170 → 7,771 input tokens; 62,208 cached → 0; 484 → 343 output; 22.0¢ → 7.6¢ (2.9×); 12/12 checks both | `zodchi:docs/try.md`, repeated in README/for-agents | Arithmetic is consistent with stated rates ($8 new input, $0.40 cache read, $40 output per 1M). **n = 1 task, 1 run per arm**, GPT-6.3 Astra medium, different system instructions/tools/cache, extra local commit for Zodchi; preparation, lead chat, and comparison excluded; no raw data/logs/task/commit/scripts in repo. Treat as anecdote, not a benchmark. |
| "Free"/"бесплатный" | README | Software is MIT; live provider calls consume Codex/Claude account limits; Decisions requires API key and explicit `--paid` budget. |
| Project stays unchanged until explicit transfer | README | Implemented at the Git index/HEAD level via clone + locked apply/commit. Clone is explicitly **not a security sandbox**; checks run as the user and can touch anything. |
| Platforms: Windows x64, macOS arm64/x64, Linux x64 | Releases/CI | Assets exist (zip/pkg/tar). macOS PKG unsigned/unnotarised; Windows has installer/autoupdate/skill sync; macOS/Linux require manual `project skills sync`. Onboard documented as verified on Windows x64 only. |
| "Not a sandbox" / privacy limits | `zodchi:docs/verify.md`, `zodchi:docs/privacy.md` | Honest and repeated: no OS isolation; prompts, images, responses, command paths stored; no encryption found; 7-day cleanup documented as only when a new job is sent (prune code not found in gateway source); no delete-one command; partial/no-audit disclaimer. |
| Test/quality maturity | CI, `quality.mjs`, `gate.mjs`, `check.mjs` | 74 Rust acceptance files (417 scenarios, 16,341 LOC), 369 frozen `.case` snapshots, 91 frozen acceptance hashes, 9 gateway test files (42 `#[test]`), 63 `.mjs` scripts. Source policy forbids ad-hoc Rust `#[test]` outside `gateway/tests` and forbids JS/PowerShell test frameworks; CI runs Windows + Ubuntu + macOS arm64 + macOS Intel; `gate.mjs --policy` enforces frozen hashes. Timing/size hot gate (`1000 ms` hot, `5000 ms` edit rebuild) runs in `gate.mjs verify`/Windows packaging, not in Linux/macOS CI. Baseline artifact has inconsistencies (`edit_build_ms` 5000 in frames vs 15000 in baseline; 482 ms vs 437 warning; release exe limit 703,436 vs 110% of 640,512). |
| Project maturity | GitHub API 2026-12-23 | 41 stars, 6 forks, 1 open issue, 0 closed issues, 149 PRs, 463 commits, 1 contributor (`Inkasor`), 107 releases (many prereleases), created 2026-08-24, pushed 2026-12-14. `1.0.12`–`1.0.15` all shipped within ~17 hours. No `SECURITY.md`, issue templates, or CoC visible. Open issue #148 reports non-ASCII/Cyrillic paths dropped in 1.0.14 onboard; head has Unicode-aware `isSafePath` and Cyrillic acceptance tests, so appears addressed but remains open/unconfirmed. |
| Model/price names | defaults/code/README | External availability and pricing cannot be verified from the repo; the report hardcodes a dated rate table and returns `null` for unknown models. |

For comparison, trace-mcp's published evidence is materially stronger in methodology:
- **PR review context benchmark**: 60 merged bug-fix PRs across 6 open-source repos; median
  13,595 → 1,732 input tokens (**−86.9%**), p90 44,246 → 6,150; cost median $0.0408 → $0.0052
  at $3/Mtok; symbol readability 174/176 non-wrapper changed symbols carry bodies; 12 PRs
  skipped because the diff touched no indexed symbol; **10 loss cases published** (2 cost more
  than file reads, 2 lost a changed-symbol body, 6 saved under half); pinned dataset SHAs and
  a re-run script. Measured at 3.48.1 `e5ae1038` on 2026-12-22.
- **Quality arm**: 67% vs 65% comprehension, 0.80 vs 0.58 false positives/PR, measured on an
  earlier prompt set and explicitly **not re-run** on the repacked context; an earlier
  preregistered run is published as a miss (50% vs 65%, −15 points). This is the standard of
  evidence Zodchi's single-run claim lacks.
- **Response-token benchmark**: 67.4% reduction over 18,329 weighted calls, 25 tools measured,
  23 with baselines, 4 tools return more tokens than credited, 2 overhead tools; 66.5% all-in;
  baseline half still a hand-estimate and labelled so.
- **Benchmark Lab**: 8-fixture pinned battery, exact `o200k_base` counting; file-reading arm
  82,412 tokens/13 calls (8/8), minimal 512 tokens (7/8), standard 13,657 (8/8); published as a
  historical measurement with the minimal miss kept. Embedding and decision-retrieval evals and
  claim-integrity tests also exist.

### trace-mcp baseline to reuse (3.48.1)

- **Retrieval (`src/retrieval/`)**: pluggable retriever registry with lexical (FTS5/BM25),
  semantic (vector), hybrid, graph-completion, summary, feeling-lucky, search-text, search-tool,
  search-bundles, and search-sessions retrievers; five retrieval modes (`single`, `tiered`,
  `drill`, `flat`, `get`).
- **Scoring (`src/scoring/`)**: weighted hybrid (identity 40 / relevance 30 / PageRank 15 /
  recency 10 / type 5), Signal Fusion weighted reciprocal-rank fusion over lexical, structural,
  similarity, and identity channels, calibrated retrieval confidence, freshness, pins, search
  cache, structured assembly, and adaptive budgets (task 8k, feature 4k, bundle 8k, pack 50k;
  floors 2k/1k/2k/10k; scales 100%→75%→50%→min as raw session tokens pass 50k/100k/200k).
- **Intent (`src/intent/`)**: offline heuristic domain classifier, domain taxonomy builder,
  domain store (SQLite) exposing `get_domain_map`, `get_domain_context`, `query_by_intent`,
  `get_cross_domain_deps`; task intent classification (`bugfix|new_feature|refactor|understand`)
  inside `get_task_context`.
- **AI (`src/ai/`)**: local ONNX embeddings by default; Ollama/LM Studio/llama.cpp detection;
  OpenAI, Anthropic, Gemini, Vertex, Voyage behind explicit consent
  (`src/ai/consent.ts`, `trace-mcp consent grant <provider>`); quota breaker, inference cache,
  tier router, embedding pipeline, reranker, summarization pipeline, vector store/sqlite-vec,
  Ask/search synthesis, AI tools (`explain_symbol`, `suggest_tests`, `review_change`,
  `find_similar`, `explain_architecture`). Rust `trace-ai` mirrors vectors/cache with ONNX
  features off by default.
- **Memory (`src/memory/`)**: SQLite + FTS5 decision graph with seven decision types, manual and
  agent capture, session mining (Claude Code/Claw Code/Codex/Hermes providers), confidence
  review queue (≥0.75 active, 0.45–0.75 pending, <0.45 dropped), code linkage, temporal and
  branch/service scoping, staleness verification, LLM consolidation/clustering/memo, heat
  decay, audit log; session journal/resume/activity store/compaction economics/sweeper;
  `get_wake_up`, `plan_turn`, `query_decisions`, `search_sessions`, `get_change_impact`
  enrichment.
- **State/eval/analytics**: `trace_state_*` (SQLite revisions/checkpoints/rollback, merge
  patch, ~150–250-token serializer), session analytics and optimization rules, measured-only
  savings report, Benchmark Lab, recall harness, eval runner, OTel spans, compute guard
  ceilings (`timeout_ms 15s`, `rss_mb 3000`, `iterations 2,000,000`).
- **Hooks/clients/plugins**: guard hook suite (PreToolUse enforcement for Read/Grep/Glob/Bash/
  Agent, worktree-aware, repeat-read limits), PreCompact snapshot, session start/end/stop/
  user-prompt-submit, reindex, worktree, mirror; four skills (`trace-mcp`, refactoring, codemod,
  pre-commit); Claude and Codex plugin manifests; desktop/client wiring for ~20 MCP clients.
- **Rust workspace (`rust/crates/`)**: `trace-core`, `trace-store`, `trace-parse`, `trace-index`,
  `trace-ai`, `trace-daemon` (MVP HTTP/SSE), `trace-mcp`, `trace-cli`, `trace-testkit`, and
  `conformance`; parity is partial (worktree branch index, preset surface, TOON, etc. remain
  mostly TS-side).
- **Tests/guards**: 1,257 `*.test.ts` files, Rust crates, 25+ docs claim-integrity tests
  (README numbers, config index, tool surface, benchmark claims, public boundary), isolated
  `~/.trace` test home, CI shards plus Rust workflows.

---

## 4. Feature matrix — trace-mcp 3.48.1 vs Zodchi 1.0.15

Legend: ● strong / ■ partial / ○ absent / — not applicable here.

| Capability | trace-mcp | Zodchi | Read |
|---|---|---|---|
| Cross-language symbol graph | ● 81 languages, 91 framework integrations, tree-sitter two-pass, framework edges, subproject topology | ○ profile file list only; optional one-file LSP `documentSymbol` names | trace-mcp far ahead |
| Context selection | ● hybrid lexical/semantic/graph retrievers, Signal Fusion, PageRank, adaptive budgets 8k/4k/8k/50k, packs, task/feature context, `plan_turn`, wrapper-node token caps | ■ deterministic allowlist; planner narrows files; ≤1 MiB request; no symbol/line/edge selection | adopt allowlist strictness; beat with graph selection |
| Planner → writer → reviewer roles | ○ one-shot AI helpers only (summaries/rerank/consolidation/ask); no role graph | ● strict JSON plan, scoped writer, separate reviewer, defaults Astra/Terra/Astra, `--stop-after` | adopt orchestration |
| Provider access | ■ API providers (OpenAI/Anthropic/Gemini/Vertex/Ollama/local ONNX/Voyage), explicit consent, quota breaker, cache, tier router | ● local Codex app-server and Claude CLI subscription bridge, read-only/no-tools, auth checks, env scrub | adopt only behind strict consent/isolation; prefer existing providers first |
| Isolated verification | ○ worktree index sharing, no disposable clone/check runner | ● `git clone --no-local --no-hardlinks`, separate `.git`, own checks, integrity snapshots | adopt |
| Proof/regression evidence | ○ static risk/impact/CI report; no baseline red→green gate | ● `--prove` red-before/green-after, exit-code evidence rules, `--regression` green baseline + forced review | adopt |
| Test proposal approval | ○ `get_tests_for`/suggest_tests only; no execution approval | ● planner proposes test in `tests/`, `checks/`, or `cases/`, SHA-256 binds code/path/base/profile/goal/check, distinct allowlist, immutable after approval | adopt |
| Bounded repair loop | ○ no patch repair loop | ● 3 total attempts, single-failing-check/edit repair, ≤8 KiB previous patch, category-based stop, adaptive escalation, `--manual` | adopt |
| Atomic landing | ○ no patch apply/commit transaction | ● `git apply --index --check`, tree/parent/branch verification, lock, reject assume-unchanged, explicit commit | adopt |
| Receipts/history/resume | ■ session journal, trace_state checkpoints, session resume; not verification receipts | ● `.git/zodchi-project/*.json`, checksummed staged state, lock generations, short-ID history, `--patch`, resume by UUID | adopt receipt model, improve storage location/retention |
| Per-role usage/cost | ■ session analytics, savings report (measured-only, $4/Mtok Opus reference, min 25 calls), OTel spans; no role spend | ● per-role tokens/cache/output/ms, event counts, repeatCalls, dated API estimate with nulls | adopt role report; keep trace-mcp's measurement discipline |
| Static quality mechanisms | ● 8 quality-gate rules, CI report, blast radius, risk score, edit-safety verdict, security scan, antipatterns, clones, dead exports, untested symbols | ○ checks are arbitrary exit-code commands; risk is filename regex + planner bool | beat |
| Change risk / review trigger | ● `assess_change_risk`, `check_edit_safe` (signature/untested/complexity), impact depth, coverage gaps | ■ sensitive path regex, explicit `--review`, regression, planner `risk` | beat |
| Session memory / decisions | ● code-linked decision graph, review queue, mining, temporal/branch/service scopes, wake-up ~300 tok, consolidation/clustering | ■ project history and staged state only | trace-mcp ahead |
| Client skills/plugins | ● 4 skills, Claude + Codex plugins, hook suite (guard, precompact, session lifecycle, worktree, mirror), 20+ client wiring | ■ 1 read-only skill, Claude + Codex manifests, marketplace, sync/auto-update on Windows, no message hooks | adopt guide-style one-call orientation; keep hook depth |
| Read-only onboarding | ○ no `guide` equivalent | ● `project guide` one call, no model/checks/writes/network, filtered output, ready `commands` | adopt |
| Install/update UX | ■ npm/global CLI, install-app, init/clients/update, lazy loads | ■ Windows installer + scheduled auto-update + pinned hashes; macOS PKG unsigned; Linux tar | trace-mcp not worse; avoid forced scheduled updates |
| Local-first/privacy posture | ● local index, ONNX default, explicit consent for remote AI, opt-out daily ping, telemetry opt-in/noop, published field list | ■ local project state, but gateway persists full prompts/images/responses/jobs unencrypted; 7-day cleanup conditional; no delete-one | beat: no prompt/job persistence by default, TTL + delete |
| Sandbox honesty | ● docs state local asks; guard hooks are advisory/enforcement not OS sandbox | ● docs repeatedly say clone is not a sandbox; checks run as user | preserve honesty |
| Platform | ● Node + Rust across macOS/Windows/Linux; desktop app | ■ Windows-first; macOS package unsigned; Linux tar; source builds for macOS/Linux | trace-mcp ahead |
| Test/CI maturity | ● 1,257 TS test files (987 `tests/` + 270 under `src/`), Rust crates, 25+ docs claim-integrity tests, OTel/CI workflows | ■ 369 frozen `.case` snapshots, 74 Rust acceptance files/417 scenarios, 42 gateway tests, strict source policy; single contributor | each strong; trace-mcp broader suite, Zodchi unusually disciplined E2E |
| Evidence rigor | ● preregistered/pinned benchmarks, loss cases, reproducible scripts, claim tests | ■ one-run anecdote; no raw artifacts; consistency of documented limits is otherwise good | trace-mcp far ahead |
| Extensibility | ● plugin registry (languages/framework/integration), MCP + CLI, server/daemon | ■ JSON profiles and arbitrary check commands, role `extends` one level | trace-mcp for semantic depth; Zodchi language-agnostic checks |

---

## 5. What to adopt or beat

### Adopt (port the mechanism, not the Rust/Node implementation)

1. **Profile contract**: tracked strict JSON; allowlisted editable files + explicit create
   slots; named checks with argv/timeouts; slots; `purpose`; duplicate-key rejection; profile
   size/path/symlink/case/Windows-device validation; checked commands frozen from scope.
2. **Proof-first quality gate**: baseline in a clone; `--prove` requires named check red first;
   only exit codes 1–125 are evidence; green baseline switches to `--regression` with forced
   review; only names/codes leave the check runner.
3. **Disposable clone**: `git clone --no-local --no-hardlinks`, separate object store, remove
   origin, verify base/clean, env allowlist, bounded output, SIGKILL timeout, before/after
   snapshot of HEAD/status/tracked+guarded hashes, ownership-verified cleanup.
4. **Atomic land**: explicit commit only, lock, `--check` before apply, verified tree equality,
   exact status paths, no assume-unchanged/skip-worktree, parent/tree/branch verification, and
   truthful `headMoved` handling when a post-commit error occurs.
5. **Planner/writer/reviewer separation**: strict schemas, plan-scoped writer allowlist,
   independent review call, risk/explicit/regression trigger, findings that block transfer,
   `--stop-after` inspect points.
6. **Bounded repair**: 3 attempts total; structured correction only (phase + names/codes +
   ≤8 KiB previous patch); stop on auth/limits/timeout/provider/schema/unknown; `--manual`
   replan; frozen test across retries; adaptive-to-review escalation.
7. **Approved test proposal**: test directory boundary, reserved-name ban, SHA-256 binding of
   code/path/base/profile/goal/check, separate single-file allowlist, approval only by explicit
   resume, immutable after approval.
8. **Receipt + history + resume**: hash-bound identity, event log, stage/nextAction, resumable
   state with checksum and PID/host locks, short-ID display, `--patch` explicit, read-only
   report.
9. **Per-role usage report**: exact token decomposition incl. cache, per-role ms, attempt and
   repeat counts, integer dollar estimate with dated basis and `null` for unknown; never claim
   subscription savings.
10. **One-call read-only guide + portable skill**: `guide` returns filtered status and exact
    next commands; skill tells host agent to ask before trust/model calls/commits; no message
    interception; works in both Claude Code and Codex.

### Beat

1. **Context selection by graph, not whole files.** Replace profile-file dumping with:
   `plan_turn`/`get_task_context` to find focus, `get_change_impact`/`get_call_graph` for
   affected callers, `get_tests_for`/`get_untested_symbols` for test targets,
   `query_decisions` for linked decisions, and token-budgeted assembly (`src/scoring/`) for
   symbol/line spans. Keep the full-file allowlist for patch safety, but send only the spans
   the role needs plus a hash/provenance record. This directly attacks Zodchi's largest token
   waste: an allowed file is resent whole to planner and writer on every attempt.
2. **Risk-aware review trigger.** Replace sensitive-filename regex + planner boolean with
   trace-mcp's existing deterministic evidence: `assess_change_risk`, `check_edit_safe`,
   change impact, test coverage gaps, quality gates, security scan on touched files, and
   framework edges (e.g. route/model/template coupling). Return machine-readable reasons in the
   receipt; keep explicit `--review` and `--regression` as overrides.
3. **Language/framework breadth.** Zodchi checks are language-agnostic but blind; trace-mcp
   knows 81 languages/91 frameworks, tests-to-source reach, routes, ORMs, and cross-service
   topology. Use that to choose tests, predict blast radius, and explain review findings.
4. **Privacy-preserving default.** Keep trace-mcp's local-first posture: no prompt/job
   persistence by default, no unencrypted state, explicit consent per remote provider, short
   TTL + `delete`/`prune`, receipts containing only hashes/names/codes/counters, patch text
   only on explicit save, no scheduled auto-update. Zodchi's gateway stores full prompts, images,
   responses, diagnostics, commands and repo paths; only completed jobs older than 7 days are
   cleaned and only when a new job is sent. Do not reproduce that.
5. **Reliable, measurable reporting.** Adopt trace-mcp's measured-only savings rules and
   pinned, loss-published benchmark methodology; never quote a single-run token saving as a
   benchmark. Add a verification benchmark with fixtures, exact tokenizer, failure cases, and
   committed JSON that docs claims tests read.
6. **Client portability.** A single skill/guide usable from Claude Code, Codex, OpenCode,
   Cursor and other MCP clients; no Windows-first installer or PowerShell requirement; cross-
   platform CLI; guide output redaction tested against hostile filenames.
7. **Tool-surface discipline.** Zodchi has no tool surface to speak of; trace-mcp already pays
   ~2.1K tokens at session start for the minimal preset (11 tools) and ~18.4K for full 183
   (both at the shipped minimal verbosity; `description_verbosity: "full"` roughly doubles the full surface).
   Add at most one or two verification tools, put the common path in CLI, and keep heavy
   execution behind explicit config; update `docs/_data/counts.yml` and claim tests if the
   count changes.
8. **Retention and cleanup as a first-class feature.** Provide `verify history --prune`,
   `--delete <id>`, configurable TTL, and a report that says when data is partial — the
   opposite of Zodchi's "cleanup only on new jobs" and "no single-job delete".

### Avoid

- **Single-run evidence as product proof.** Keep trace-mcp's preregistration, loss cases, and
  build-stamped results.
- **Whole-file prompts as default context selection.** An allowlist bounds damage; it does not
  minimize tokens.
- **Filename regex as risk model.** It misses tests, callers, migrations, and framework edges.
- **Unencrypted prompt/job persistence and indefinite retention.** Mention it in privacy docs is
  not a substitute for not storing it.
- **Marketing "free" / "unchanged" without the qualifiers** (MIT software ≠ free provider calls;
  clone protects Git state ≠ sandbox).
- **Forced scheduled updates and unsigned macOS packages.**
- **Copying Windows-only install/update flows.** trace-mcp's users span clients and platforms.
- **Adding many MCP tools to expose every step.** CLI + one read-only/one gated tool is enough.

---

## 6. Prioritized tickets

Sequencing: Q-01 → Q-02 → Q-03 → Q-04 → Q-05 form the no-model verification core. Q-06 can start
once Q-04 exists (fake-provider tests first); Q-07–Q-11 depend on Q-06; Q-12 depends on Q-05;
Q-13 depends on Q-05/Q-07; Q-14 depends on Q-04; Q-15 depends on Q-04; Q-16 is optional/last.
Keep product code out of this doc PR; these tickets are for separate implementation PRs.
In the ticket file lists below, a `+path` marks a **new** file that does not exist yet; an
unmarked path already exists in this repository.

### Q-01 (P0) — Verification profile contract and read-only validator

**Goal:** Make the editable scope and check commands an explicit, strictly validated, tracked
artifact, with no execution at parse time.

**Files:** new `+src/quality/verification-types.ts`, `+src/quality/verification-profile.ts`,
`+src/cli/verify.ts` (new command group), register in `src/cli.ts`, new
`+tests/quality/verification-profile.test.ts`; extend `src/config.ts` only for verification
defaults; regenerate `docs/config-index.md`; document in `docs/configuration.md`.

**Required behavior:**
- Strict Zod schema + custom duplicate-JSON-key detector: `version:1`, `name`, `files` 1–64,
  `create` 0–64, `checks` 1–16 (`name` unique, bare `argv[0]`, ≥1 arg, each ≤1000 no NUL,
  `timeoutMs` 1000–1,800,000), optional `tools` slots, optional `purpose`; reject unknown keys.
- Profile ≤64 KiB; tracked regular file at repo root-relative path; no symlinks; no case
  collisions; profile cannot list itself; create must be absent/untracked/non-ignored with real
  tracked parent directories; reject Windows device names/control chars/traversal.
- `trace verify profile validate <path> [--json]`: exits 0 valid / 2 invalid; reports machine-
  readable errors; never spawns checks, writes nothing, no network/model calls.

**Acceptance criteria:**
1. Valid profiles from the examples parse; every bound above has a negative test.
2. Symlink profile, untracked profile, self-edit, duplicate JSON key, traversal/absolute path,
   reserved Windows name, existing create target, ignored create path, >64 KiB, >64 files,
   >16 checks, duplicate check names all fail with stable error codes.
3. `--json` output on failure contains no absolute paths? (local CLI may show path; ensure no
   raw file content and exit 2).
4. `pnpm test -- tests/quality/verification-profile.test.ts` and
   `tests/docs/config-index.test.ts` pass; `pnpm run docs:config-index --check` clean.

### Q-02 (P0) — Disposable isolated clone and check runner

**Goal:** Execute profile checks in a fresh, verifiable clone with no writes to the original
and bounded, truthful failure reporting.

**Files:** new `+src/quality/isolated-clone.ts`, `+src/quality/check-runner.ts`,
`+tests/quality/isolated-clone.test.ts`; reuse `src/compute-guard.ts` ceilings; helper only from
`src/utils/git-worktree.ts` if needed (do not confuse index routing with execution isolation).

**Required behavior:**
- Trust/preconditions: real repo root; clean status including untracked; HEAD committed; no
  in-progress merge/rebase/cherry-pick/revert/bisect/sequencer; reject redirected Git env
  (`GIT_DIR`, `GIT_WORK_TREE`, `GIT_INDEX_FILE`, `GIT_COMMON_DIR`, `GIT_OBJECT_DIRECTORY`,
  `GIT_NAMESPACE`, …); temp dir outside repo; explicit `--trust-here` equivalent never replaces
  a configured trusted root.
- Clone: `git clone --no-local --no-hardlinks --quiet --no-recurse-submodules
  -c core.autocrlf=false -c core.eol=lf`, remove origin, verify HEAD==base and clean clone.
- Run checks with cwd clone, environment allowlist, disposable `CARGO_TARGET_DIR` outside the
  clone, `CARGO_TERM_COLOR=never`, `CARGO_NET_OFFLINE=true`, `shell:false`, SIGKILL timeout,
  output tail capped per stream, rows `{name, slot?, ms, code}` only.
- Snapshot before/after: HEAD, `status --porcelain -z --untracked-files=all`, tracked hashes,
  guarded create-path hashes; any mutation → `integrity` failure.
- Cleanup: ownership `(dev,ino)` check; remove only created entries; report `cleanup:false` on
  failure; lock to prevent concurrent land/cycle in same store.

**Acceptance criteria:**
1. Tests create temp repos and prove: helper clone has separate `.git` from original, no
   `origin`, base HEAD, clean status; original HEAD/status unchanged after checks.
2. A check that edits a tracked file fails with `integrity`; modifying the original repository
   is detected; creating a guarded file is detected; leaving an untracked file is detected.
3. Timeout returns `code:null` (never treated as check evidence); output over cap is truncated
   and not stored in receipt; spawn failure is distinguished from exit code.
4. Dirty repo, HEAD moved, in-progress operation, redirected Git env, repo-internal temp path
   are all refused before any check runs.
5. Cleanup succeeds on pass and fail; simulated cleanup failure sets `cleanup:false`; no temp
   dirs remain in the success tests; `pnpm test -- tests/quality/isolated-clone.test.ts` passes.

### Q-03 (P0) — Proof/regression baseline classifier

**Goal:** Make evidence a typed state transition, not a boolean from a log.

**Files:** new `+src/quality/verification-proof.ts`, `+tests/quality/verification-proof.test.ts`;
uses `check-runner.ts`.

**Required behavior:** `evaluateBaseline(profile, clone, {prove?, regression?})`:
- baseline all green → only `regression` allowed, returns `{kind:'regression', checks}`;
- baseline red → only `prove` allowed; first failed check name must equal `prove`; its code must
  be integer 1–125; `null`/126/127/128–255 rejected with distinct error codes;
- returns `{kind:'red', check, checks:[{name, code}]}`; only names/codes retained;
- refuses `--prove` on green, `--regression` on red, unknown check names before any model call.

**Acceptance criteria:**
1. Unit/integration tests cover all branches (green+regression; red+prove match; mismatched
   first-failure; multiple failures; 0; 125; 126; 127; 128; 255; timeout/null; spawn failure;
   unknown check).
2. Error messages are fixed strings (no logs/paths), and no raw check stdout/stderr appears in
   returned object or persisted state.
3. No model/provider is invoked by this module; original repo untouched (clone only).
4. `pnpm test -- tests/quality/verification-proof.test.ts` passes.

### Q-04 (P0) — Literal patch validation, atomic land, receipts, history

**Goal:** Apply only strict literal edits in the clone; land only by explicit command after
verification; persist hash-bound receipts and resumable state with safe retention.

**Files:** new `+src/quality/verification-patch.ts`, `+src/quality/verification-land.ts`,
`+src/quality/verification-receipts.ts`, `+src/quality/verification-history.ts`,
`+tests/quality/verification-land.test.ts`, `+tests/quality/verification-receipts.test.ts`.

**Required behavior:**
- Patch: exactly `{edits:[{file,old,new}]}`; allowed files/create only; all edits validated
  before first write; unique non-empty `old` in LF-normalised file; `old!==new`; new file one
  edit empty `old`/non-empty `new`; no symlink/special/case collision/traversal; non-empty
  change.
- Land: hold lock under `~/.trace/verification/<project-hash>/land.lock` (0600 file, 0700 dir)
  and never in the project `.git`; dry-run returns `commit:null` and re-verifies original
  unchanged; commit uses `git apply --index --whitespace=nowarn --check` then apply, verifies
  index tree == verified clone tree, status exactly expected `M`/`A` paths, rejects
  assume-unchanged/skip-worktree, commits only literal paths with parent==base and tree==clone
  tree, verifies branch/head unchanged; failure after apply reports observed state without
  auto-rollback and sets `headMoved` truthfully.
- Receipts: `~/.trace/verification/<project-hash>/receipts/<runId>.json` (0600, atomic tmp +
  rename, ≤1 MiB); fields: version, runId/key, mode, stage, base, profile path+hash, goalHash,
  role provider/model/effort, checks names/codes, changed paths + before/after hashes, commit,
  failure phase, timings, usage, `ok`, `headMoved`, `cleanup`; **never** goal text, patch text,
  source, logs, or absolute repo paths. Create receipt for failed runs after start; none for
  argument/trust/preflight failures.
- State/resume: canonical checksum over `[identity,data]`; identity = base, profilePath/hash,
  goalHash, roles, work options; atomically persist; reject resumed state with tampered
  checksum/patch hash/changed base/profile/goal/roles; lock generations with PID/hostname
  liveness; short ID lookup only when unambiguous.
- History/privacy: read-only `history` list/detail; `--patch` prints saved patch only with an
  explicit flag; add `delete <runId>` and `prune --older-than <days>` (default off/0);
  configurable retention; receipt/doc path redaction. No repo `.git` writes by default.

**Acceptance criteria:**
1. Patch rejects wrong keys, unknown file, test file, create conflict, duplicate `old`, missing
   `old`, no-op, symlink, case collision; rejects before first write.
2. Dry-run leaves HEAD, index and working tree byte-identical. Commit creates exactly one
   commit, parent==base, tree==verified clone tree, only allowed paths changed; refuses dirty
   or moved base and assume-unchanged/skip-worktree.
3. Simulated failure after apply reports state and `headMoved` without rollback; cleanup failure
   after commit reports both facts; lock prevents concurrent land and manual lock removal is
   refused while holder alive.
4. Receipt JSON contains no goal/patch/source/check-output text; tampering any bound identity
   field causes resume refusal; receipt atomic write leaves no partial JSON on simulated crash.
5. `delete` removes exactly one run; `prune` respects TTL and never touches unrelated dirs;
   `--patch` requires explicit flag and emits only the saved patch.
6. Tests pass under `+tests/quality/verification-land.test.ts` and
   `+tests/quality/verification-receipts.test.ts`.

### Q-05 (P0) — `trace verify` CLI and minimal MCP surface

**Goal:** Expose the no-model workflow through the existing CLI/MCP patterns without inflating
the tool surface.

**Files:** `+src/cli/verify.ts`, `src/cli.ts`, new `+src/tools/quality/verify-change.ts`,
`src/tools/register/quality.ts`, new `+tests/quality/verify-cli.test.ts`; if adding a tool:
`docs/_data/counts.yml`, `docs/tools-index.md` (regenerated via `pnpm run docs:tools-index`),
`docs/tools-reference.md`, `README.md`/`CLAUDE.md` counts updated per claim tests.

**Commands** (`run` requires configured role providers; `check`, `apply`, `history`, `report`,
`guide`, and `--resume --commit` on a saved patch do not):
- `trace verify profile validate <path>`
- `trace verify check <profile> [--trust-here]` (clone + run checks; receipt)
- `trace verify apply <profile> <patch> [--with <patch>]... [--commit] [--trust-here]`
- `trace verify run <profile> <goal> (--prove <check> | --regression) [--review] [--adaptive]
  [--manual] [--test-file <path>] [--resume <id> [--commit | --approve-test <sha256>]]
  [--stop-after plan|write|review] [--save-patch <out>] [--brief] [--trust-here]`
- `trace verify history [<id> [--patch]]`, `trace verify report <id>`,
  `trace verify guide [<profile>]`.
- One MCP tool `verify_change` with actions `guide|status|history|report|run|apply`:
  `guide|status|history|report` always read-only; `run|apply` disabled by default and require
  explicit `verification.mcp_execution: true` + `trusted_root` matching cwd. JSON output uses
  single-line receipts; exit codes 0 ok, 1 check/verification failure, 2 usage/validation,
  3 gateway running (only when roles enabled). `--brief` prints only run id, stage, changed
  paths, check names/codes, attempt/model-call counts, next action.

**Acceptance criteria:**
1. End-to-end temp-repo test: `check` writes receipt; `run --prove` with fake writer fails
   before fix, passes after, leaves original clean, then explicit `--resume --commit` creates
   one commit; `--regression` requires green baseline; `--stop-after plan|write|review` pauses
   and resumes.
2. CLI JSON is parseable single-line on stdout; errors go to stderr with fixed categories and
   no raw logs; exit codes match the table; `--brief` includes no patch/source text.
3. `verify_change` read-only actions make no writes/network/model calls; execution action is
   refused unless config flag and trust both match; adding the tool updates counts/docs and
   `tests/docs/readme-claims.test.ts`, `tests/docs/tool-surface.ts`, `tests/docs/tools-index.test.ts`
   all pass.
4. `trace verify guide` runs no checks/providers/network, writes nothing, filters control
   characters, absolute paths, and `..`, and works with hostile filenames in a fixture.
5. `pnpm test -- tests/quality/verify-cli.test.ts` and `pnpm run typecheck` pass.

### Q-06 (P1) — Planner → writer → reviewer orchestration over trace-mcp AI providers

**Goal:** Port the role separation with strict schemas and trace-mcp's consent/provider layer,
without the subscription bridge (that is Q-16).

**Files:** new `+src/quality/role-runner.ts`, `+src/quality/role-prompts.ts`,
`+src/quality/role-schemas.ts`, `+src/quality/verification-work.ts`; reuse
`src/ai/consent.ts`, `src/ai/tracker.ts`, `src/ai/quota-breaker.ts`, `src/ai/tier-router.ts`,
`src/ai/errors.ts`; extend `src/config.ts` (`verification.roles`); tests
`+tests/quality/role-runner.test.ts`.

**Required behavior:**
- Role config `{plan, write, review}` each `{provider, model, effort?}`; no default remote
  calls—verification requires explicit config or an explicit CLI model flag, and obeys existing
  `trace-mcp consent grant <provider>` for remote providers; local providers work offline.
- Prompts: goal + allowed sources + plan schema; writer gets only plan-selected files/create,
  plan steps, frozen test (if any), bounded correction; reviewer gets plan + patch + check
  rows + structured change evidence (Q-08). Label all repo content as untrusted data; injection
  guard wording; hard prompt cap (1 MiB) and per-role token budget; reject oversized before the
  provider call.
- Strict output validation: plan `{steps[], files[], create[], risk}` with subset checks and
  booleans; writer patch `{edits[]}` following Q-04; reviewer `{approved:boolean, findings:
  string[]}` (findings count/length capped); any extra/missing key is a schema failure.
- Process: `--stop-after plan|write|review`; review veto blocks commit and in work mode causes
  replan with findings as untrusted feedback; no plan/review path may write to the clone or
  original; writer patch applied only to clone.
- Events/usage: record per-role `{kind, ok, called, usage, ms, failure?}` from provider
  responses/tracker; only fixed failure categories (`auth`, `limits`, `timeout`, `provider`,
  `schema`, `oversized-prompt`, `configuration`, `unknown`); no raw provider error text or
  model output in receipts/state.

**Acceptance criteria:**
1. Fake-provider tests assert: plan prompt contains allowed files/goal but no writes occur;
   writer prompt contains only plan-selected files; reviewer prompt contains plan+patch+check
   rows but not unrelated files; each schema violation is refused before any mutation; oversized
   prompt is refused before provider invocation.
2. Remote provider invocation is blocked without consent; local provider works without consent;
   role config precedence is explicit and tested; secrets never appear in printed errors.
3. `--stop-after` states are persisted and resumable; rejected review prevents `--commit` and
   triggers replan in work mode with findings; accepted review still requires explicit
   `--resume --commit`.
4. Usage/event records contain numbers/enums only; incomplete provider usage yields null
   fields rather than zeros; `pnpm test -- tests/quality/role-runner.test.ts` passes.

### Q-07 (P1) — Graph-guided context selection for planner and writer

**Goal:** Beat Zodchi's file-level context selection using trace-mcp's graph, tests, and
decision memory, while preserving the strict editable allowlist.

**Files:** new `+src/quality/context-planner.ts`; integrate with
`src/tools/navigation/task-context.ts`, `src/tools/navigation/plan-turn.ts`,
`src/tools/navigation/context-bundle.ts`, `src/scoring/adaptive-budget.ts`,
`src/scoring/assembly.ts`, `src/tools/analysis/impact.ts`, `src/tools/navigation/` test helpers;
new `+tests/quality/context-planner.test.ts`, `+scripts/bench-verification.ts` (shared with Q-13).

**Required behavior:**
- Given a goal and profile allowlist, seed candidates using `plan_turn`/`get_task_context`
  (FTS + semantic + graph), expand with `get_change_impact` (depth configurable), `get_tests_for`,
  `get_untested_symbols`, and linked `query_decisions`; rank with existing Signal Fusion and
  confidence; return plan targets `{file, symbol_id?, start_line, end_line, why}` plus optional
  full-file fallback only when a required edit cannot be localised.
- Send writer only the allowed files' selected spans + minimal surrounding context/signatures
  within a configurable input budget (default ≤8k tokens for task context, ≤4k for feature;
  hard cap per role); include attachment metadata (path, line ranges, hash) so the final patch
  is still validated against the full clone file; planner receives a bounded candidate map, not
  every file body.
- Allowlist remains absolute: never include/edit files outside profile; never send deleted/
  untracked/unrelated data; if selection confidence is low or spans miss, fall back explicitly
  (`fallback:'whole-file'`) and record reason.
- Budgets scale with `computeAdaptiveBudget`; default and clamp values documented; planner and
  writer prompt byte counts recorded for measurement.

**Acceptance criteria:**
1. On a fixture repo with large files (>200 KiB total) and a small relevant region, planner and
   writer prompt tokens are measured with the pinned tokenizer and reduce input tokens by ≥60%
   versus the whole-profile baseline while passing the same acceptance checks; results committed
   in the Q-13 JSON (no hardcoded prose numbers).
2. Selected spans cover all changed regions on the fixture; a deliberate omission forces
   `fallback:'whole-file'` and is logged; writer still cannot edit outside profile/plan scope.
3. No files outside the allowlist appear in any provider prompt; symbol ids/paths are validated
   against the live index; prompt hard caps enforced before any provider call.
4. Unit tests for empty index, no matching symbols, deleted files, large file, multi-file plan,
   malicious filenames; `pnpm test` targeted tests pass.

### Q-08 (P1) — Evidence-based review policy

**Goal:** Replace filename heuristics with deterministic graph/quality risk, and pass its
reasons to the reviewer and receipt.

**Files:** new `+src/quality/review-policy.ts`; consume `src/tools/quality/check-edit-safe.ts`,
`src/tools/analysis/impact.ts`, `src/tools/quality/quality-gates.ts`,
`src/tools/quality/security-scan.ts`, `get_tests_for`; tests
`+tests/quality/review-policy.test.ts`.

**Required behavior:**
- `needsReview(plan, scope, evidence)` returns `{review:boolean, reasons:[{code, detail}]}` and
  is true when: explicit `--review`; `--regression`; planner risk true; any touched path outside
  allowlist? (refuse instead); sensitive-path regex retained as defense-in-depth (`.github`,
  migrations, lockfiles, config/security/auth/credential, etc.); `assess_change_risk` ≥
  configurable threshold; `check_edit_safe` verdict not `safe_to_edit` (signature_impact,
  untested, complexity_risk); dependent files/consumers beyond threshold; new untested exported
  symbol; quality gate breach on changed symbols; critical security findings on touched files.
- Thresholds configurable under `verification.review` and included in receipt identity/report;
  defaults chosen conservatively but testable; no model calls during policy evaluation.
- Reviewer receives structured evidence (impact entries, test gaps, gate/security findings,
  check rows) and findings feed the existing retry loop; veto blocks landing; reasons persisted
  as codes only.

**Acceptance criteria:**
1. Fixtures prove: high-risk signature change on a safe path triggers review; untested symbol
   triggers review; low-risk single-line local change can skip; `--review` and `--regression`
   always trigger; filename regex remains covered.
2. Every decision records machine-readable reasons and threshold config in the receipt;
   thresholds override tests pass; no model call in policy tests.
3. `pnpm test -- tests/quality/review-policy.test.ts` passes; no changes to existing quality
   tool output shapes unless backward compatible.

### Q-09 (P1) — SHA-256 approved test proposal

**Goal:** Let the planner write a missing test, but only executable after explicit hash
approval, and immutable during repair.

**Files:** new `+src/quality/test-approval.ts`, integrate into `verification-work.ts` /
`+src/cli/verify.ts`, tests `+tests/quality/test-approval.test.ts`; reuse `get_tests_for` for
suggestions.

**Required behavior:**
- Test path restricted to tracked/new files under `tests/`, `checks/`, `cases/`; not in
  profile files/create; no `.`/`..` segments; no reserved basenames (`build.rs`, `package.json`,
  `cargo.toml`, `conftest.py`, `sitecustomize.py`, executables/dynamic libraries); existing
  source single-link ≤128 KiB, valid UTF-8, no mixed newline/NUL.
- Freeze hash = SHA-256 over canonical JSON `[version, runId, base, profilePath, profileHash,
  goalHash, check, path, createFlag, existingFileHash, code]`; show `{path, check, create,
  code, sha256}` and block checks/writer until `--resume <id> --approve-test <sha256>`.
- Approved test installed under a distinct single-file allowlist; writer cannot edit it; order
  is original checks green without test → test added and prove check red → writer fixes product
  → commit includes test+product change; change to code/path/base/profile/goal/check invalidates
  approval; approval incompatible with `--commit`/`--stop-after plan`; veto or manual replan
  respects attempt limit; test code ≤32 KiB.

**Acceptance criteria:**
1. Plan proposing test in allowed dir stores proposal only; no check/writer call before
   approval; resume with matching SHA runs; any field mutation causes hash mismatch and refusal.
2. Reserved names, outside-dir paths, existing editable test, >32 KiB code, invalid UTF-8
   refused; approval + commit in one call refused.
3. Correct-oracle flow passes; removing/altering the frozen test between write attempts is
   rejected; approved test allowed to run only after original baseline is recorded green.
4. `pnpm test -- tests/quality/test-approval.test.ts` passes.

### Q-10 (P1) — Bounded repair loop and adaptive routing

**Goal:** Copy Zodchi's bounded repair semantics with strict failure classification and no
unbounded model spend.

**Files:** new `+src/quality/retry-policy.ts`, wire into `role-runner.ts` and
`verification-work.ts`; tests `+tests/quality/retry-policy.test.ts`.

**Required behavior:**
- Author attempts max 3 total; each attempt increments and is recorded; refusal after 3.
- Automatic repair only on `edit` failure or `checks` failure with exactly one failed check
  code 1–125; correction payload `{phase, checks:[{name,code}], previous?: patch <=8 KiB}`; no
  raw logs/paths; plan and frozen test unchanged across repair.
- No automatic retry on auth/limits/timeout/provider/configuration/schema/cancel/unknown
  outcome; decision by fixed category. `--manual` disables automatic repair and re-plans with
  failure names/codes on resume; incompatible with adaptive/test-file.
- Adaptive route (configurable thresholds, defaults matching research): skip planner when
  named prove check, red baseline on that check, no prior failure/veto, no test-file, no create,
  ≤3 files, source bytes ≤16 KiB, goal ≤4 KiB, no sensitive path; single file = author only;
  2–3 files = author + forced review (`risk:true`); any failure escalates to review.
- All attempts/repeat calls recorded for Q-11; gateway exit `3`/unknown never retried.

**Acceptance criteria:**
1. Tests with fake provider + fixture checks: first edit failure repaired with ≤8 KiB previous
   patch; second failure repaired; fourth attempt refused; failure feedback contains only names
   and codes; oversized previous patch omitted.
2. Multi-failing check does not auto-repair (structured refusal); timeout/auth/schema errors
   stop with their category; `--manual` re-plans; adaptive thresholds boundary tests at files
   1/2/3/4, bytes 16 KiB±1, goal 4 KiB±1, create/test/file/sensitive cases.
3. Adaptive single skips planner/review; adaptive fast forces review; failure forces review on
   next attempt; no gateway call when baseline/route validation fails.
4. `pnpm test -- tests/quality/retry-policy.test.ts` passes.

### Q-11 (P1) — Per-role usage and cost report with measured-only accounting

**Goal:** Give the same per-role economics as `project report` without repeating its
measurement caveats.

**Files:** new `+src/quality/usage-report.ts`, integrate with `src/ai/tracker.ts`, reuse
measured-only rules from `src/savings-report.ts`, expose via `trace verify report <id>`;
tests `+tests/quality/usage-report.test.ts`; docs section in `docs/quality/zodchi-integration-spec.md` or
`docs/configuration.md`.

**Required behavior:**
- Read stored verification events only; never query a provider or network; normalize token
  semantics across providers: `inputTokens` inclusive of cache reads, `cachedInputTokens`,
  `cacheCreationInputTokens`, `uncachedInputTokens`, `outputTokens`, `cacheHitPercent`; provider
  adapter records enough to distinguish inclusive vs exclusive input (OpenAI-style vs
  Anthropic-style).
- Per-role provider/model/effort, calls, attempts (write events), repeatCalls, activeMs,
  timing fields, checks passed/total, accepted/transferred booleans.
- Estimate only from a dated, committed price table with integer math and explicit `basis`;
  above-context long rate support; unknown model/token field/incomplete events → `null`, never
  partial sums presented as exact. Never equate API estimate with subscription or invoice.
- Follow trace-mcp savings-report principles: below a minimum call count or when events lack
  usage, print "not enough data" rather than 0; label hand-estimated baselines.
- Redact: no goal, patch, source, logs, absolute paths; numeric/enum fields only.

**Acceptance criteria:**
1. Fixtures for OpenAI-style inclusive input, Anthropic-style exclusive input, missing cache
   fields, unknown model, multi-role, incomplete events produce exact expected JSON; null
   propagation tests; no rounding drift (integer cents).
2. A fixture reproducing the published example rates (84,170/7,771 totals with given rates)
   yields the expected $0.2200/$0.0759-style arithmetic; wrong/incomplete usage yields null.
3. Report is read-only, no network/provider call (test stubs fail if called), no source/goal/
   patch/paths in output; JSON schema/round-trip test.
4. `pnpm test -- tests/quality/usage-report.test.ts` passes and `docs` claims tests unaffected.

### Q-12 (P1) — Read-only verifier guide, skill, and client packaging

**Goal:** Provide a Zodchi `project guide`-equivalent and a portable skill that prevents host
agents from guessing flags or auto-granting trust.

**Files:** new `+src/quality/guide.ts`; `src/cli/verify.ts guide`; new
`+skills/trace-mcp-verify/SKILL.md`, `skills/README.md`; update `.claude-plugin/plugin.json`,
`.codex-plugin/plugin.json` (skills are directory-based; verify manifests `skills` field),
`plugin.json` description if needed; `+tests/quality/guide.test.ts`; docs links.

**Required behavior:**
- `trace verify guide [profile]` is read-only: no check execution, no provider calls, no
  network, no writes, no trust grant. Returns version, profile state (`selected`/`draft`/
  `choose`/`unknown` analogous to trace-mcp naming), missing checks/tools, latest 5 runs, pending
  run and next action, proof/regression/review rules, ready-made commands (`history`, `report`,
  `detail`, `patch` only on explicit), and optional suggested profile derived from tracked
  `.trace-mcp.json`/manifests/test files. Filter control chars, absolute paths, parent refs,
  300-char fields; document filter limits.
- Skill content: one guide call first; read-only orientation; explain what remains with the
  host agent; show proof vs regression choice; never claim trust; state that checks/providers
  consume user privileges/subscription; inspect patch locally before `--commit`; use full id
  for resume; keep history/patch/logs local; no automatic commits or test approvals; no
  downloading/running by default.
- Package skill via existing plugin directories for Claude Code and Codex (and generic
  skills install); update `skills/README.md`; conflict-check with existing four skills. No
  message hooks added.

**Acceptance criteria:**
1. Guide tests on fixture repos: no profile → `unknown`/draft suggestion with reasons; tracked
   valid profile + clean trusted root → runnable; dirty repo or missing variable → explains
   blocker; never spawns checks/providers (stub asserts zero calls), never writes, never
   network.
2. Adversarial repo names/check names/branch names with newlines, ANSI, absolute paths, `..`
   are filtered; output matches documented limits; `next` always present.
3. Skill files pack/validate; `plugin.json` manifests parse; docs claim tests pass; no increase
   in tool count if guide is CLI-only.
4. `pnpm test -- tests/quality/guide.test.ts` passes.

### Q-13 (P2) — Verification benchmark corpus and claim gate

**Goal:** Measure the new loop the way trace-mcp measures context savings, so claims cannot
regress into anecdotes.

**Files:** new `+benchmarks/verification/dataset.json` (fixtures + tasks + good/bad patches +
expected check outcomes, pinned repo SHAs/hashes), `+benchmarks/verification/README.md`,
`+scripts/bench-verification.ts`, `+docs/_data/verification_bench.json`,
`+tests/docs/verification-claims.test.ts` (or extend `benchmark-claims.test.ts`),
`.github/workflows/eval.yml` (deterministic portion).

**Required behavior:** deterministic offline arm (no provider) measures: proof/regression
classification accuracy, false accept/reject, source-mutation count (must 0), cleanup, receipt
completeness; optional model arm records tokens with pinned exact tokenizer per role, retries,
wall time; compare whole-profile vs graph-selected context and naive vs proof loop. Pre-register
fixtures before running, publish losses, stamp build version/commit. Claims in docs must be
generated from the JSON and enforced by tests.

**Acceptance criteria:**
1. `pnpm tsx scripts/bench-verification.ts` (or documented script) runs offline fixture arm
   deterministically; JSON includes dataset hash, build SHA, per-case rows, losses, summary.
2. At least one negative control (bad patch must be rejected), one proof-red case, one
   regression-green case, one "no model" case; zero source mutations across all cases.
3. `+tests/docs/verification-claims.test.ts` fails when JSON and doc numbers diverge; CI eval
   workflow runs the non-LLM portion; README/docs only quote generated numbers with build stamp.

### Q-14 (P2) — Link verification evidence into decision memory

**Goal:** Make verified change outcomes discoverable later without storing source/patch.

**Files:** new `+src/quality/verification-memory.ts`; integrate with
`src/memory/decision-store*.ts`, `src/memory/enrichment.ts`, `src/tools/register/memory.ts`,
`src/tools/register/quality.ts`; tests `+tests/quality/verification-memory.test.ts`.

**Required behavior:** opt-in recording of verification outcomes as `bug_root_cause` (failed
attempt, check name, phase) or `discovery` (accepted fix + check names + commit hash) linked to
file path/symbol ids, branch-aware, through existing confidence/review queue; no goal text,
patch, logs, or absolute paths; `get_change_impact`/`plan_turn` can surface "previous
verification failed on check X" for touched symbols; dedupe and prune with decision store GC.

**Acceptance criteria:**
1. With recording enabled, a finished verification creates a decision with correct type,
   linked file/symbol, branch, and no source/goal/patch fields; disabled config stores nothing.
2. `query_decisions`/`get_change_impact` enrichment returns the verification evidence; confidence
   queue rules apply; re-running same run doesn't duplicate.
3. Targeted tests pass; decision store migration/version tests unaffected.

### Q-15 (P2) — Batch apply and multi-patch atomicity

**Goal:** Port `--with`-style multi-patch verification (2–8 ready patches, one clone, one check
run) with strict non-overlap and atomic failure.

**Files:** `+src/quality/verification-patch.ts`, `verification-land.ts`, `+src/cli/verify.ts`,
tests `+tests/quality/verification-batch.test.ts`.

**Required behavior:** `verify apply PROFILE PART1 --with PART2... [--commit]`; 2–8 parts;
each part strict edits schema, saved-patch envelope accepted only if base/profile/hash match;
reject duplicate file across parts; total input ≤1 MiB; one clone/one check run; if any part
fails all are rejected; commit includes all changed paths in one commit; no proof/scope flags
combined (or explicit documented restriction); dry-run unchanged.

**Acceptance criteria:**
1. Two/three disjoint patches apply in one clone and pass checks; overlapping file rejected
   before mutation; >8 parts, >1 MiB, wrong envelope/hash/base all rejected.
2. One failing check blocks entire batch; original untouched; dry-run no commit; `--commit`
   creates one commit with exact union of paths; receipt records parts count.
3. Targeted tests pass.

### Q-16 (P2, conditional) — Optional local-subscription provider adapter

**Goal:** Only if users ask for subscription reuse: provide an opt-in adapter with strict
isolation, never as the default and never storing prompts/responses.

**Files:** new `+src/quality/providers/subscription-codex.ts`,
`+src/quality/providers/subscription-claude.ts`, `src/config.ts`, `src/ai/consent.ts` extension,
tests with fake binaries; privacy docs update.

**Required behavior:** disabled by default; explicit per-provider consent + config; auth check
for Claude (`loggedIn`, `authMethod`, `apiProvider`); env scrub/allowlist; read-only/sandbox
mode, no shell/tools/MCP/approvals for Codex, no tools/slash commands/session persistence for
Claude with fresh temp settings; prompt via stdin or private 0600 file, never argv; bounded
timeout; exit codes; unknown/still-running outcome never auto-retried; per-role concurrency
limit; no prompt/response/job persistence beyond in-memory metrics; receipts contain only hashes
and counters; OS keychain/CLI login only, never secrets in logs.

**Acceptance criteria:**
1. Default off; without consent/flag no subprocess spawns. Fake-binary tests assert env scrub,
   flags/args, no shell injection, timeout/kill behavior, auth refusal, unknown-outcome no
   retry.
2. No prompt/response files left after success/failure; metrics only in events/receipts.
3. Security review documented in PR; privacy docs updated; `pnpm test` targeted tests and
   existing provider tests pass.

---

## 7. Security and privacy caveats

### 7.1 Observed in Zodchi 1.0.15 (must not be copied)

- **Trust is permission to execute.** `--trust-here`/`Z3_TRUSTED_ROOT` authorises profile
  commands as the current user. The clone is not a sandbox; checks can read/write anything the
  user can, including network and home directories. The environment allowlist for checks is
  not a security boundary (PATH-resolved binaries and cargo/rust toolchains remain available).
- **File content egress.** A `project run` prompt contains whole allowed files, goal text,
  purpose, and LSP symbol names. `project work` planner sees all allowed files; writer sees the
  plan-narrowed files; reviewer sees plan/patch/checks and (non-adaptive) profile scope. There
  is no DLP/secret redaction inside prompts. Goals, profiles, `.zodchi/facts.md`, and repo roles
  are model input; docs explicitly say do not put secrets in them.
- **Gateway persistence.** Job directories store full prompt text, role, image copies,
  responses and generated images, a copy of prior request on continuation, unfiltered Codex
  diagnostics, commands and changed paths, and a job list with repository paths. Docs state no
  encryption was found; 7-day cleanup of completed jobs is documented as happening only when a
  new job is sent (so not a hard retention bound, and no prune/retention code was found in
  `gateway/src` in this snapshot). Incomplete jobs and some corrupt-journal records can
  persist indefinitely, and there is no delete-one-job command. Request temp files may remain on
  crash; Claude `once` temp files/settings may remain on abnormal termination. OpenAI key is in
  the OS keychain (or env), never in argv/env of curl.
- **Receipts/state are sensitive.** `.git/zodchi-project` receipts hold base/model/profile
  hashes, changed paths, check codes, and timing/usage; staged state under `~/.zodchi` holds
  saved patches (source), plan/review text, job usage; `project history --patch` and any backup
  or archive of the project/state folder can copy source code. Exclusion from Git does not
  encrypt or prevent backup capture.
- **Status filtering is partial.** `project guide`/`project report` apply allowlists and drop
  control chars/absolute paths/parent refs, but Zodchi's own privacy doc says the filter has
  not been exhaustively tested and does not cover actual model requests, gateway job stores, or
  `history --patch`. Error text generally is filtered, but any tool output can still carry local
  paths; documents warn not to paste raw history/patch/logs into issues.
- **Commit semantics are subtle.** A non-zero exit after `--commit` does not prove no commit;
  inspect `commit`, `headMoved`, and Git history. No automatic rollback; a stale `land.lock`
  must not be removed while any cycle may run. `--commit` requires `--resume` and re-runs the
  saved patch; a post-apply failure reports the original's state without undo.
- **Test approval executes code.** `--approve-test SHA256` is permission to execute
  model-authored code with user privileges. Approval binds one file/version but does not
  analyze test intent or sandbox execution; reserved-name checks are denylist-based. Only
  approve tests whose code and path you have read; `--approve-test` cannot be combined with
  `--commit` or `--stop-after plan`.
- **Supply chain/auto-update.** Windows installer is a downloaded PowerShell script that
  verifies SHA-256 of the archive (checksum does not authenticate authorship), writes under
  `%LOCALAPPDATA%`, changes client plugin state, and by default installs a per-user scheduled
  update. macOS PKG is unsigned/unnotarised (do not disable Gatekeeper; prefer local source
  build). Skill sync invokes each client's own plugin CLI. Nothing here is a security audit.
- **Dependency restore is not isolation.** Optional npm/pnpm restore runs offline with scripts
  disabled and no user config, but executes as the user and depends on pre-populated caches;
  a compromised cache or toolchain is out of scope.

### 7.2 Non-negotiable requirements for trace-mcp integration

1. **Local-first and consent-gated.** Verification roles use trace-mcp's existing provider
   layer and explicit consent (`src/ai/consent.ts`); no remote call happens merely because a
   config file exists. Require explicit config or flag, and print the selected role
   provider/model/effort in `--json` output before spending tokens.
2. **Do not persist prompts, responses, images, or raw logs by default.** Store only receipts
   with hashes/names/codes/counters/timings; never write receipts into the project `.git` by
   default (use `~/.trace/verification/<hash>/`, 0700 dirs/0600 files, atomic rename). Optional
   saved patch goes outside repo, no overwrite, 0600, explicit flag.
3. **Provide retention controls from day one.** TTL config (default finite), `history --prune`,
   `delete <runId>`, and an explicit "partial data" indicator in reports; never claim cleanup
   that requires a new job.
4. **Clone isolation honesty.** Always run checks in a fresh clone with separate `.git`, never
   in the original; block redirected Git env; snapshot and verify integrity; document that this
   is not an OS sandbox. Never run checks during `profile validate`/`guide`.
5. **Explicit trust ceremony.** Require a per-invocation trust flag or a configured trusted
   root matching the real cwd; do not persist trust from `guide`, do not auto-trust a repo
   because a profile is tracked. Refuse dirty/moved/in-progress repos.
6. **Allowlist and patch discipline.** Enforce profile file/create allowlists, no symlinks/case
   collisions/Windows device names/self-edit; validate all edits before first write; freeze
   paths named in check commands; test proposals only in test dirs, reserved names banned,
   SHA-256 approval + distinct single-file allowlist.
7. **No automatic commit and no retry on unknown outcomes.** Landing is explicit and locked;
   verify tree/parent/branch; report headMoved truthfully; never retry gateway timeout,
   provider failure, schema failure, or unknown job outcome; bounded repair only for edit or
   single check failure 1–125.
8. **Provider hygiene if subscriptions are ever added (Q-16).** Explicit per-user enablement,
   auth status check, env scrub/allowlist, read-only/no tools/no MCP/no approvals, fresh temp
   config, prompt via stdin/0600 file, timeout, dedupe key per project, no prompt/response
   persistence, no secret output. Otherwise prefer existing API/local providers.
9. **Tool surface and docs integrity.** Prefer CLI commands over new MCP tools; if adding one,
   update `docs/_data/counts.yml`, `docs/tools-index.md`, `docs/tools-reference.md`, README
   claims, and skill docs; run `tests/docs/*claims*` and `tool-surface` tests. Keep the
   session-start schema cost in mind (minimal preset ~2.1K tokens including instructions).
10. **Measurement honesty.** Use `src/savings-report.ts` measured-only principles for role
    usage: no dollars without dated basis, no partial sums, nulls for unknown usage, no
    subscription-savings claim. Publish benchmark losses and pin fixtures/build SHAs in Q-13.

---

## 8. Open questions and suggested validation order

1. **Provider strategy:** start with trace-mcp's existing providers (Q-06) and only evaluate a
   subscription bridge (Q-16) if users explicitly ask; check client ToS and security review
   before shipping any bridge.
2. **Patch representation:** Zodchi requires literal `old`/`new` edits with exact-once matching.
   trace-mcp's refactoring tools produce symbol-level operations; for verification patches keep
   literal edit validation (Q-04) as the safe interchange, and let refactoring tools emit that
   form or a preview.
3. **Storage location:** preview spec uses `~/.trace/verification/<hash>/`, not `.git`; confirm
   with memory/daemon storage conventions (`~/.trace/` already owns index/analytics/decisions).
4. **Whether to expose `verify_change` over MCP at all:** CLI-first keeps session-start token
   cost flat; if agents need it, add one tool and measure the added schema/instruction cost
   against the savings on Q-07/Q-13 fixtures.
5. **Success metrics for Q-13:** accepted-change rate without human edit; false accept (bad
   patch passed) and false reject; tokens per role and total per accepted change; attempts per
   accepted change; wall-clock; proof/regression evidence coverage; zero source mutations.
6. **Adoption criteria:** ship P0 no-model verification first (Q-01–Q-05) and validate on
   trace-mcp's own repo profiles (e.g. TypeScript tests/typecheck, Rust cargo test/clippy) using
   frozen fixture repos; only then enable role orchestration.

---

## Appendix A — Primary sources read

Zodchi `v1.0.15` (`bd5dc0a6`):
`README.md`, `AGENTS.md`, `CONTRIBUTING.md`,
`docs/{for-agents,verify,report,install,privacy,try,onboard,layout,lod,marketing,release}.md`,
`gateway/README.md`, `gateway/src/{provider,roles,queue,store,jobs,codex,claude,decisions,slots,schema,process,cli,main}.rs`,
`scripts/project-{profile,cycle,work,staged,guide,history,state,report,usage,role,attempt,retry,proof,git,patch,author,deps,skills,demo}.mjs`,
`scripts/{cycle,quality,check,gate,tools}.mjs`, `roles/{text.json,decisions.json,text.md}`,
`config/{project-tools,engine,gateway,acceptance,frames,project-defaults}.json`,
`plugins/zodchi/**`, `.claude-plugin/marketplace.json`, `.codex-plugin/**`,
`cases/acceptance/src/*.rs` (sampled; 74 files total), `cases/base/*.case` (counted 369),
`.github/workflows/ci.yml`. GitHub API: repo metadata, releases, contributors, issues/PRs.

trace-mcp `3.48.1` (`944b0019`):
`README.md`, `package.json`, `docs/{architecture,quality-gates,decision-memory,analytics,privacy,telemetry,reduce-claude-code-token-usage,pr-context-benchmark,configuration,config-index,tools-index,tools-reference,comparisons,rust-ai,rust-daemon}.md`,
`docs/_data/{counts.yml,pr_context_bench.json,pr_context_quality.json,response_tokens.json,benchmark_lab.json}`,
`src/retrieval/**`, `src/scoring/**`, `src/intent/**`, `src/ai/**`, `src/memory/**`,
`src/tools/{quality,navigation,analysis,register}`, `src/tools/quality/check-edit-safe.ts`,
`src/worktree-delta.ts`, `src/registry-worktree.ts`, `src/utils/git-worktree.ts`,
`src/savings-report.ts`, `src/session/**`, `src/state/**`, `src/ci/**`, `src/cli/**`,
`hooks/**`, `.claude-plugin/**`, `.codex-plugin/**`, `skills/**`, `rust/crates/**`,
`tests/**` (inventory), `.github/workflows/*.yml`.

## Appendix B — Exact constants quick reference

| Constant | Zodchi value |
|---|---|
| Profile size / file count / create count / check count | 64 KiB / 64 / 64 / 16 |
| Check timeout | 1,000–1,800,000 ms |
| Model request cap / role instructions cap / output schema cap | 1 MiB / 64 KiB / 64 KiB |
| Goal / patch / test code caps | 1 MiB / 1 MiB / 32 KiB (existing test ≤128 KiB) |
| Work author attempts | 3 total |
| Repair feedback previous patch cap | 8 KiB |
| Adaptive route thresholds | ≤3 files, ≤16 KiB source bytes, ≤4 KiB goal, no create/test/sensitive |
| Gateway prompt / images / image bytes | 1 MiB / 8 / 20 MiB |
| Gateway wait default / max; role timeout default / max | 540 s / 3,600 s; 30 min / 60 min |
| Proof evidence exit codes | 1–125 accepted; null, 126, 127, 128–255 rejected |
| Patch batch | 2–8 parts, total ≤1 MiB |
| Job cleanup | documented: completed jobs >7 days removed only when a new job is sent; not found in gateway source; no single-job delete |
| Report price basis | `standard-api-2026-12-14`; long context >272,000 tokens: input/cache ×2, output ×1.5 |
| trace-mcp PR benchmark | 60 PRs, 6 repos, 13,595 → 1,732 tokens/PR (−86.9%), $0.0408 → $0.0052 |
| trace-mcp response benchmark | 67.4% (18,329 calls; 25 tools; 4 cost more, 2 overhead; 66.5% incl. overhead) |
| trace-mcp surface | 183 tools, 10 resources, 81 languages, 91 framework integrations; minimal 11 tools ≈2.1K tokens |
