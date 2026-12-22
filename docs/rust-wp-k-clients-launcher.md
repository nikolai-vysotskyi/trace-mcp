---
layout: default
title: "WP-K — Rust client configs, launcher and packaging hooks"
description: "Compatibility matrix, intentional deviations and verification notes for the WP-K Rust client-config and launcher port."
noindex: true
---

# WP-K — Rust client configs, launcher and packaging hooks

Status: **implemented in `rust/crates/trace-cli`** (modules `clients/*`,
`launcher.rs`) plus new packaging scripts under `scripts/`. Existing TypeScript
sources (`src/init/mcp-client.ts`, `src/init/launcher.ts`, `...`) are untouched
and remain the reference. Existing release workflows are untouched until the
rollout gates in
`artifacts/trace-mcp-29/rust-rewrite-packaging-launcher-ci-rollout-spec.md`
(G0/G1) are met.

Contracts implemented:

- `artifacts/trace-mcp-20/client-config-contract.md` — 21 client identifiers,
  detection/writers/status, prompt blocks, IDE rules, launcher shim/env.
- `artifacts/trace-mcp-29/rust-rewrite-packaging-launcher-ci-rollout-spec.md`
  — npm optional package matrix/staging/verification, arch/dependency audit,
  `launcher.env` additive engine keys, native launcher ownership sidecar,
  macOS signing helper, rollout gating.
- Machine-readable matrix contract:
  `rust/fixtures/contracts/wp-k-client-config-matrix.json`
  (verified against runtime output by
  `rust/crates/trace-cli/tests/clients_cli.rs`).

## 1. Client compatibility matrix (21 identifiers)

`trace clients status|update|disconnect|prompts` mirror `src/cli/clients.ts`.
Server key is `trace`; legacy `trace-mcp` is recognized on disk and
deleted/replaced on every write. Args are always `["serve"]`; command is always
the stable launcher path (`$TRACE_MCP_HOME/bin/trace`, `.cmd` on Windows).
Global scope carries no `cwd`; project scope adds `cwd = <project>` except for
`claude-code` / `claw-code` (they run from the project root already) and
OpenCode (its expected entry never carries `cwd`).

| Client | Scope | Format / top-level key | Global path (`~` = `$HOME`) | Project path | Entry / notes | Pickup |
|---|---|---|---|---|---|---|
| `claude-code` | global+project | JSON `mcpServers` | `~/.claude.json` | `<project>/.mcp.json` | `{command,args,cwd?}`; no project cwd; Claude-family hooks dir `.claude`; also CLAUDE.md block writers | restart-session |
| `claw-code` | global+project | JSON `mcpServers` | `~/.claw/settings.json` | `<project>/.claw.json` | same as Claude Code; hooks dir `.claw` | restart-session |
| `claude-desktop` | global-only | JSON `mcpServers` | macOS `~/Library/Application Support/Claude/claude_desktop_config.json`; Win `%APPDATA%/Claude/...` | — | refuses write/remove while Claude.app running; verifies entry survived (Claude.app clobber race) | restart-app |
| `cursor` | global+project | JSON `mcpServers` | `~/.cursor/mcp.json` | `<project>/.cursor/mcp.json` | `{command,args,cwd?}` | restart-app |
| `windsurf` | global+project | JSON `mcpServers` | `~/.windsurf/mcp.json` | `<project>/.windsurf/mcp.json` | `{command,args,cwd?}` | reload-window |
| `continue` | global+project | JSON `mcpServers` | `~/.continue/mcpServers/mcp.json` | `<project>/.continue/mcpServers/mcp.json` | `{command,args,cwd?}` | reload-window |
| `junie` | global+project | JSON `mcpServers` | `~/.junie/mcp/mcp.json` | `<project>/.junie/mcp/mcp.json` | `{command,args,cwd?}` | restart-app |
| `jetbrains-ai` | manual | XML (IDE-managed) | `~/Library/Application Support/JetBrains/*/options/mcpServer.xml` (detected) | — | no write; `init`/`update` report skipped with launcher snippet; status `unmanageable` | — |
| `codex` | global+project | TOML `[mcp_servers.trace]` | `~/.codex/config.toml` | `<project>/.codex/config.toml` | `command`, `args`, optional `cwd`, optional `.env` sub-table; legacy `trace-mcp` section removed | restart-session |
| `hermes` | global-only | YAML `mcp_servers.trace` | `${HERMES_HOME:-~/.hermes}/config.yaml` | — | `command`, `args`, optional `cwd`, `timeout: 180`, `connect_timeout: 120`; legacy entry removed | restart-session |
| `amp` | global+project | JSONC literal key `amp.mcpServers` | `${HOME}/.config/amp/settings.jsonc` if exists, else `.json` | `<project>/.amp/settings.jsonc` if exists, else `.json` | `{command,args,cwd?,env?}`; comments/formatting preserved | restart-session |
| `warp` | manual | none (cloud-synced UI) | `<Warp Settings → Agents → MCP servers>` | — | no write; skipped with paste snippet (or "File-based MCP servers" hint if Claude Code selected); presence probe only for detection | — |
| `factory-droid` | global+project | JSON `mcpServers` | `~/.factory/mcp.json` | `<project>/.factory/mcp.json` | adds `type: "stdio"` + `cwd` in project scope | restart-session |
| `cline` | global-only | JSON `mcpServers` | `<VS Code User>/globalStorage/saoudrizwan.claude-dev/settings/cline_mcp_settings.json` | — | VS Code User: mac `~/Library/Application Support/Code/User`, Win `%APPDATA%/Code/User`, Linux `~/.config/Code/User` | hot-reload |
| `kilocode` | global-only | JSON `mcpServers` | `<VS Code User>/globalStorage/kilocode.kilo-code/settings/mcp_settings.json` | — | legacy extension config only; never writes Kilo CLI `~/.config/kilo/kilo.jsonc` | reload-window |
| `antigravity` | global-only | JSON `mcpServers` | `~/.gemini/config/mcp_config.json` | — | never reads/writes deprecated `~/.gemini/settings.json` | reload-window |
| `minimax-code` | global-only | JSON `mcpServers` | first existing of `~/.minimax/mcp.json`, `~/.minimax/mcp/mcp.json`, `~/.mavis/mcp/mcp.json`, `~/.mavis/mcp.json`; else `~/.minimax/mcp.json` | — | prefers existing candidate | restart-app |
| `zed` | global+project | JSONC `context_servers` | `${XDG_CONFIG_HOME:-~/.config}/zed/settings.json` (mac/Linux); `${APPDATA}/Zed/settings.json` (Win) | `<project>/.zed/settings.json` | entry stamped `source: "custom"`; matcher ignores `source`; comments/formatting preserved | restart-app |
| `kimi` | global-only | JSON `mcpServers` | `~/.kimi/mcp.json` | — | global-only | restart-session |
| `opencode` | global+project | JSONC `mcp` | `~/.config/opencode/opencode.jsonc` if exists, else `opencode.json` | `<project>/opencode.jsonc` if exists, else `opencode.json` | `{type:"local", command:[launcher,"serve"], enabled:true}`; no `cwd` even in project scope; comments preserved (see deviations) | restart-session |
| `orchestrator` | global-only | connector via `ao` CLI | `ao connector add trace -- <launcher> serve` (resolved `ao`: `TRACE_MCP_AO_BIN`/`TRACE_MCP_AO_CLI`, `AO_INSTALL_BIN_DIR`, `~/.local/bin/ao`, `~/.ao/host/...`, PATH) | — | list/add/remove via `ao connector list --json`; legacy `trace-mcp` connector removed | restart-session |

Status shape (`clients status --json`):
`{scope, projectRoot, statuses:[{client, configPath, status, staleReason?,
hook, pickup, level, configExists}]}` with statuses
`missing | up_to_date | stale | unmanageable | unknown`, stale reasons
`command | args | cwd | env | alwaysLoad | fields | legacy-key | type |
enabled | entry-missing | parse-error`, hook `active | missing | na`,
level `base | standard | max | null`, pickup codes above or `null`.

`clients update/disconnect --json`:
`{scope, projectRoot, clients:[...], steps:[{target, action, detail?}]}` with
actions `created | updated | skipped | already_configured | removed |
already_absent`. Exit code is 1 when any step is `skipped` with a detail
starting `Error:` (matching TS; e.g. missing `ao`, Claude.app running).
Unknown client names produce `skipped` / `Unknown client`; manual-only clients
produce the contract's manual skips. Project root defaults to the process cwd
(explicit `--project` is honored).

Claude-family tool-prefix migration (`mcp__trace-mcp__` → `mcp__trace__`) runs
after client updates for selected Claude-family clients, rewriting global
`settings.json` and project `settings.local.json` byte-surgically (no trailing
newline normalization), matching TRA-650.

## 2. Format codecs and comment preservation

| Format | Clients | Implementation | Comment preservation |
|---|---|---|---|
| Standard JSON | claude-code, claw-code, claude-desktop, cursor, windsurf, continue, junie, factory-droid, cline, kilocode, antigravity, minimax-code, kimi | parse → mutate `mcpServers` → pretty JSON (2-space) atomic write; malformed file overwritten | No (JSON has no comments; matches TS `atomicWriteJson`) |
| JSONC | amp, zed, opencode; removal for all JSON clients | `jsonc-parser` CST (`set_value`/`append`/`remove`) | Yes — comments/formatting outside edited property preserved |
| TOML | codex | `toml_edit` (structural table edit; malformed TOML falls back to the exact TS line filter) | Yes |
| YAML | hermes | `yaml-edit` lossless CST | Yes |
| Connector | orchestrator | `ao connector list --json` / `remove` / `add` | n/a |

Atomic writes use per-process temp files + fsync + rename and reject symlinks
at the target (0600 for `launcher.env`, 0755 for shims, preserved mode for
tool-prefix rewrites).

Prompt blocks (`clients/blocks.rs`) port `src/init/md-block.ts` and
`src/init/ide-rules.ts`: CLAUDE.md / AGENTS.md routing blocks with marker
upsert and competing-tool cleanup, Cursor `trace.mdc` (reusing legacy
`trace-mcp.mdc`), Windsurf `.windsurfrules`, and `clients prompts` read-only
project state (CLAUDE.md/AGENTS.md markers, project `settings.local.json`
guard hook, tweakcc prompt detection).

## 3. Launcher (`trace-cli/src/launcher.rs`)

- Paths preserved: `$TRACE_MCP_HOME/bin/trace` (POSIX) /
  `$TRACE_MCP_HOME/bin/trace.cmd` + `trace-mcp-launcher.ps1` (Windows);
  legacy `~/.trace-mcp/bin/trace-mcp` (`.cmd`) remains a delegating symlink /
  delegating `.cmd`, repaired only when owned + signaled (migration marker or
  legacy dir), never replacing foreign files. Canonical path never moves.
- Embedded shims are the existing `hooks/trace-mcp-launcher.{sh,cmd,ps1}` assets
  (header `v0.6.16`); install writes atomically with 0755 and a UTF-8 BOM for
  `.ps1`, skips when the installed header version is current and the file is
  healthy, and reports `created`/`updated`/`already_configured`.
- `launcher.env` parsing matches the shim whitelist (comments/blanks ignored,
  one quote layer stripped, no expansion). Existing keys
  `TRACE_MCP_NODE`, `TRACE_MCP_CLI`, `TRACE_MCP_VERSION` are written exactly as
  before; additive keys `TRACE_MCP_ENGINE`, `TRACE_MCP_RUST_CLI`,
  `TRACE_MCP_RUST_VERSION`, `TRACE_MCP_LAUNCHER_VERSION` are written only when
  set. Reads accept both `TRACE_MCP_*` and short `TRACE_*` spellings, preferring
  `TRACE_MCP_*` when both differ (packaging spec §4.2).
- Engine precedence (spec §8.1): `TRACE_MCP_NO_RUST=1` → `ts`;
  `TRACE_MCP_ENGINE`/`TRACE_ENGINE` (`ts|rust|auto`, invalid → `ts`); persisted
  `launcher.env` engine; default `ts`. `TRACE_MCP_RUST_BIN` is a
  diagnostic/execution override that is never persisted.
- `setup_launcher` keeps `launcher.env` writable atomically, preserves
  engine/rust selection unless explicitly changed, validates a present Rust
  binary before writing `rust`, applies the semver downgrade guard across
  TS and Rust versions (`TRA-3165`), refuses ephemeral package caches, and
  records `pkg-roots` (deduplicated, capped at 10, ephemeral/tmp skipped).
- Ownership/health: `is_owned_shim` accepts the shim header or a native launcher
  sidecar (`bin/.trace-mcp-launcher.json`: `schema`, `kind`, `version`,
  `target`, `sha256`, `installedAt`; native version `0.7.0`).
  `check_launcher_file` reports `ok | missing | dangling_symlink | not_a_file |
  not_executable | broken_interpreter | broken_delegate | unmanaged_binary |
  foreign | unchecked`. `trace launcher status --json` exposes shim/config
  paths, health check, installed version, config, engine, rust binary path,
  legacy delegator state, sidecar and `last_init_version.txt` drift.
- Version stamp: `$TRACE_MCP_HOME/last_init_version.txt` read/write/drift
  message match `src/init/version-stamp.ts`; `trace launcher status` reports
  drift against the running binary version.

## 4. Packaging hooks/scripts

New scripts (no existing workflow or release gate file changed yet):

| Script | Purpose |
|---|---|
| `scripts/rust-package-matrix.mjs` | Single source of truth for the 7 targets (label/triple/npm pkg/os/cpu/libc/arch/archive ext), archive and `npm pack` tarball names, SHA-256, root manifest reader |
| `scripts/stage-npm-publish.mjs` | Stages seven platform package dirs (`bin/trace-mcp`, `bin/trace-mcp-launcher(.exe)`, `LICENSE`, `package.json` with `os`/`cpu`/`libc`/`files`/`publishConfig`), plus publish-time `root/package.json` with exact optional pins appended to existing optionalDependencies, plus `stage-manifest.json` checksums. Accepts extracted `<binaries-dir>/<label>/` dirs or release archives. Never mutates source `package.json`/`pnpm-lock.yaml` |
| `scripts/verify-npm-stage.mjs` | Fail-closed verification of stage dir and (optional) packed tarballs: 7 targets, exact version pins, manifests/os/cpu/libc, binaries present/non-empty/executable, LICENSE, no unsupported target dir/tarball, tarball contents include both binaries and matching manifest |
| `scripts/verify-binary-arch.mjs` | Mach-O (thin 32/64, LE/BE, universal fat), ELF (32/64, endian, machine), PE/COFF detection; rejects wrong format/arch or universal binaries in arch-specific slots; optional `--audit` dependency checks (`otool -L`, `readelf -d`, `objdump -p`/`dumpbin /dependents`) failing on sqlite3/OpenSSL/Node or unexpected dynamic libs; musl must be static |
| `scripts/sign-rust.mjs` | macOS Developer ID signing with hardened runtime + secure timestamp, strict `codesign --verify`, and `TeamIdentifier` assertion; supports `--verify-only`, custom keychain/identity from env (never repository secrets) |
| `scripts/postinstall-control-plane.mjs` (modified) | Engine-aware packaging hook per spec §4.5: reads env/persisted engine selection; `ts` (default) keeps the exact legacy `launcher.env` shape; `auto`/`rust` appends `TRACE_MCP_ENGINE` + `TRACE_MCP_RUST_CLI`/`VERSION` when the optional `@trace-mcp/cli-<target>` binary exists; a verified native launcher (sidecar sha256) is preserved unless engine selection is explicitly `ts`; `ts` clears stale engine/Rust keys |

Rollout gates untouched: `release.yml`, `ci.yml`, `verify-release-assets.mjs`,
`release-please-config.json`, `package.json` scripts, Electron
`stage-server.mjs`/`electron-builder.yml` and Windows signing provider remain
for their gated PRs (spec PR 2/4/5). `scripts/postinstall-control-plane.mjs`
is the one existing packaging hook updated here (spec §4.5); its default `ts`
output is byte-identical to before so existing postinstall tests keep passing.
The new scripts are ready to be wired into `rust-ci.yml`/release jobs when
G0/G1 are approved.

## 5. Intentional deviations and decisions needed

1. **JSON key order**: standard JSON writes normalize object key order
   lexicographically (`serde_json` default map) instead of TS insertion order.
   Semantics and contract fields are unchanged; snapshots document the order.
2. **OpenCode comment preservation**: TS documentation says JSONC edits
   preserve comments, but the TS writer normalizes/drops them. Rust preserves
   comments/formatting via CST edits (per the port-notes recommendation). This
   is a deliberate user-safe deviation; revert to normalization if a byte-diff
   gate against TS is required.
3. **Codex TOML**: TS uses a line-based strip + append filter; Rust uses
   `toml_edit` so comments/unrelated tables survive and duplicate/legacy tables
   are removed structurally. Malformed TOML falls back to the TS line filter.
4. **Hermes YAML formatting**: `yaml-edit` emits indentless sequences
   (`args:\n    - serve`) instead of the YAML library's indented style; keys,
   values, defaults and comments are preserved. Comments attached to a removed
   legacy `trace-mcp` key may remain above the next key.
5. **`--project` root**: default is the current working directory;
   `findProjectRoot()` walking is not ported in this slice. Callers (desktop
   app) should pass `--project` explicitly.
6. **Hook/tweakcc installation**: WP-K grades hook state and enforcement level
   from existing settings/tweakcc files and ships prompt-block/IDE-rule writers;
   wiring `init` tiers and hook installation is WP-H, so no `init` command or
   hook asset copying is exposed here.
7. **Orchestrator CLI timeout**: `ao connector` calls have no timeout wrapper in
   this slice (TS uses 10–15 s); argument/JSON/status semantics match TS.
8. **Launcher engine keys**: reads accept both `TRACE_MCP_*` and `TRACE_*`
   spellings (preferring `TRACE_MCP_*`); writes emit canonical `TRACE_MCP_*`
   keys only (old shims ignore them). Shim probe/routing logic remains the
   embedded shell/PowerShell assets (`v0.6.16`) rather than a Rust reimplementation;
   the Rust module owns install, ownership sidecar, health and env semantics.
9. **Native launcher**: ownership sidecar schema/version (`0.7.0`) and native
   binary check are implemented; installing a native `trace-mcp-launcher`
   binary and routing argv to it is gated to the launcher rollout (G2/G3).
10. **Packaging/signing gaps**: Windows Authenticode provider/signing is not
    implemented (requires the protected release environment per spec §6.2);
    npm publishing and release-asset gate updates are gated (not wired here).
    Raw Mach-O archives are signed but not stapled (notarization remains the
    app/DMG flow).

## 6. Tests and fixtures

```bash
cd rust
cargo test -p trace-cli                                   # units + CLI + packaging scripts
cargo test -p trace-cli --test clients_snapshots          # per-format snapshots
UPDATE_WPK_SNAPSHOTS=1 cargo test -p trace-cli --test clients_snapshots  # refresh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
```

Fixtures:

- `rust/fixtures/contracts/wp-k-client-config-matrix.json` — compatibility
  matrix contract (21 clients, scope classes, launcher keys, deviations,
  packaging script list), asserted against live `clients status --json`.
- `rust/fixtures/wp-k/inputs/*` — realistic pre-existing configs (comments,
  legacy keys, neighboring settings) per format.
- `rust/fixtures/wp-k/snapshots/*` — byte snapshots (after `<HOME>` /
  `<PROJECT>` normalization) for AMP JSONC, Zed JSONC, OpenCode JSONC, Codex
  TOML, Hermes YAML, standard JSON (Claude global/project, Cursor project) and
  Factory Droid project.
- `rust/crates/trace-cli/tests/clients_cli.rs` — status/stale reasons, pickup
  values, dry-run/removal/exit codes, project/global cwd rules, hook/level/
  tweakcc detection, tool-prefix migration, fake `ao` connector lifecycle,
  launcher env engine precedence.
- `rust/crates/trace-cli/tests/packaging_scripts.rs` — synthetic Mach-O/ELF/PE
  headers, stage/verify positive+negative, tarball verification, arch/universal
  rejection, dependency-audit parsers, signing helper logic.
