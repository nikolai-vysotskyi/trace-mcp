---
noindex: true
---

# Token economy — host-aware MCP server instructions

This note records the measurements and compatibility constraints for the
compaction of the MCP `initialize` instructions block in the TypeScript server
(`src/server/instructions.ts`) and its Rust mirror
(`rust/crates/trace-mcp/src/instructions.rs`). The instructions block is sent
to every session before its first tool call, so its size is a fixed per-session
cost.

## What changed

| Area | Files | Behaviour |
| --- | --- | --- |
| Compact full block | `src/server/instructions.ts`, `instructions.rs` | Shorter intro, header, host-tool rule lines, rationalization lines, routing labels, refactor line, deferred-tools tail and project-map tail. Same sections, same gating by tool surface. |
| Generic host rubric | same | `host tool names vary — \`read\`, \`content-match\`/grep, \`glob\` to yours` — shorter, same meaning. |
| Minimal verbosity | same | Unchanged (line 4/5 host lines and the `Key tools:` block are exact). |
| Suppression notices, behavior blocks, profile table, retargeting | not changed | `src/server/client-profile.ts` and the Rust equivalents are untouched. |
| Golden snapshots | `rust/fixtures/contracts/*`, `rust/fixtures/wp-l/*` | Regenerated from the TS implementation with exact-string replacement (no JSON reformatting), so Rust and TS stay byte-identical. |
| Tests | `tests/server/instructions-host-profiles.test.ts`, `rust/crates/trace-mcp/src/instructions.rs` | Per-profile retargeting, no generic vocabulary leaks, idempotency, verbosity ordering, token budgets. |

## Measurement method

- Token counts: `gpt-tokenizer` (`encode(text).length`), the tokenizer used by
  the existing instruction budget test.
- Character counts: Unicode scalar counts (`[...text].length` in TS,
  `text.chars().count()` in Rust), as pinned in `g_instructions.json`.
- Frameworks: `"none"`; all-surface means `onSurface = () => true`.
- Before = `HEAD` sources (`git show HEAD:src/server/instructions.ts`); after =
  this change.

## Before / after

All-surface and preset surfaces (gpt-tokenizer tokens):

| Variant | Before | After | Saved | % | Chars before → after |
| --- | ---: | ---: | ---: | ---: | --- |
| `full` (generic, all surface) | 899 | 796 | 103 | 11.5% | 3705 → 3184 |
| `full` + `strict` behavior | 1199 | 1096 | 103 | 8.6% | 5062 → 4541 |
| `minimal` verbosity | 109 | 109 | 0 | 0.0% | 408 → 408 |
| `none` verbosity | 0 | 0 | 0 | — | 0 → 0 |
| preset `standard` (`full`) | 845 | 749 | 96 | 11.4% | 3486 → 2994 |
| preset `minimal` (`full`) | 678 | 591 | 87 | 12.8% | 2845 → 2377 |
| preset `router` (`full`) | 248 | 217 | 31 | 12.5% | 1090 → 903 |

Per-profile retargeting of the all-surface `full` block:

| Profile | Tokens before | Tokens after | Saved | % | Chars before → after |
| --- | ---: | ---: | ---: | ---: | --- |
| `claude-code` | 895 | 794 | 101 | 11.3% | 3662 → 3159 |
| `codex` | 906 | 805 | 101 | 11.1% | 3719 → 3216 |
| `cursor` | 899 | 798 | 101 | 11.2% | 3704 → 3201 |
| `vscode` | 899 | 798 | 101 | 11.2% | 3696 → 3193 |
| `opencode` | 895 | 794 | 101 | 11.3% | 3676 → 3173 |
| `antigravity` | 906 | 805 | 101 | 11.1% | 3742 → 3239 |
| `generic` | 899 | 796 | 103 | 11.5% | 3705 → 3184 |

Per-profile `minimal` verbosity is unchanged (108–118 tokens, 390–446 chars).
The default minimal-preset `initialize` response (`initialize.json`) drops from
2845 to 2377 chars (678 → 591 tokens).

## Why these lines

- The full block carried filler in compound sentences (e.g. "If you catch
  yourself thinking one of these, that is the signal to switch", "Anything not
  listed above is deferred, not missing: `load_tools` registers a tool for
  direct calls, `batch` dispatches one by name without registering it") while
  the tool descriptions already document parameters and behaviors. The compact
  wording keeps the rule, the claims, the escape hatches and every tool name.
- Minimal verbosity and behavior blocks are separate surfaces some hosts pick
  on purpose; their text and size are untouched.
- The full block's `Use trace-mcp tools instead of …` line exists only in
  minimal verbosity; the full block names host tools in the rule lines.

## Snapshot updates

Regenerated from TS with exact-string replacement so formatting is unchanged:

- `rust/fixtures/contracts/g_instructions.json` — all_surface, preset_surface, chars.
- `rust/fixtures/contracts/g_profile_retarget.json` — per-profile full/minimal/minimal-preset retargets.
- `rust/fixtures/contracts/g_profiles.json` — generic `hostTools.rubric` only.
- `rust/fixtures/contracts/initialize.json` — default minimal-preset instructions.
- `rust/fixtures/wp-l/golden-mcp-wire.jsonl` — 6 initialize response records.
- `rust/fixtures/wp-l/golden-mcp-schemas.json` — `presets.*.instructions` and 4× each `instructions_chars`.
- `rust/fixtures/wp-l/server-contract.json` — `protocol.instructions_examples`.
- `rust/fixtures/wp-l/shared-repo-ts-recorded.json` — standard-preset instructions.

## Audit findings (out of scope for this change)

Two read-only audits (TS economy and Rust contract parity) were run against the
current files. These pre-existing items were found but not changed because
they live outside the owned files:

- **`client-profile.ts` suppression-notice scope**: `suppressionNotice` lists
  `discover_hermes_sessions` on hosts where it is inert; the notice text and
  profile data were left as-is.
- **OpenCode tool names**: the `opencode` profile names `read_file`/`edit_file`,
  which do not match this repository's OpenCode plugin tool vocabulary (`read`,
  `edit`). The profile table is not owned by this change; flagging for a
  follow-up.
- **`resolve_client_profile` empty-env edge drift**: TS `??` lets an empty
  `TRACE_MCP_CLIENT_PROFILE` shadow config, while Rust filters empty values
  before falling back to config. Both are unchanged here.
- **`rust/crates/trace-mcp/src/protocol.rs::server_instructions()`** still
  returns an unused stale scaffold string; out of ownership.
- **`docs/rust-wp-g.md`** still lists the old 3486/2845/1090 char counts; out
  of ownership.

## Risks

- Pinned snapshots are updated intentionally; any external consumer that
  asserts the old instruction text will need the same update.
- The new TS budget test pins ceilings with ~5% headroom (830/1140/620/780/235
  tokens). Adding routing lines will require a deliberate budget update.
- Conformance baselines (`conformance_replay_baseline.json`,
  `conformance_differential_baseline.json`) store hashes of Rust responses;
  `cargo test -p trace-mcp` passed against the updated fixtures, and the
  conformance suite should be refreshed if it is run as a required gate.
- Rust production still hardcodes `detected_frameworks: "none"` while TS passes
  detected frameworks; unrelated to this text compaction, but the framework
  section differs between the two in real projects.
