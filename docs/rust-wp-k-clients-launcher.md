---
layout: default
title: "WP-K — Rust client configs, launcher and packaging hooks"
description: "Compatibility matrix, intentional deviations and verification notes for the WP-K Rust client-config and launcher port."
noindex: true
---

# WP-K — Rust client configs, launcher and packaging hooks

Status: **implemented in `rust/crates/trace-cli`** (modules `clients/*`,
`launcher.rs`, `launcher_route.rs`, binaries `trace` and `trace-mcp-launcher`)
plus new packaging scripts under `scripts/`, the TypeScript installers
(`src/init/launcher.ts`, `scripts/postinstall-control-plane.mjs`,
`packages/app/src/main/daemon-install.ts`) and the app build jobs in
`.github/workflows/release.yml`. The shell/PowerShell shims remain the
fallback when a payload has no native launcher; the TypeScript config writers
(`src/init/mcp-client.ts`, `...`) remain the reference.

Contracts implemented:

- `artifacts/trace-mcp-20/client-config-contract.md` — the WP-K port's
  21-identifier client snapshot (the live list is
  `packages/app/src/shared/mcp-detector-registry.ts`), detection/writers/status,
  prompt blocks, IDE rules, launcher shim/env.
- `artifacts/trace-mcp-29/rust-rewrite-packaging-launcher-ci-rollout-spec.md`
  — npm optional package matrix/staging/verification, arch/dependency audit,
  `launcher.env` additive engine keys, native launcher ownership sidecar,
  macOS signing helper, rollout gating.
- Machine-readable matrix contract:
  `rust/fixtures/contracts/wp-k-client-config-matrix.json`
  (verified against runtime output by
  `rust/crates/trace-cli/tests/clients_cli.rs`).

## 1. Client compatibility matrix (21-identifier WP-K snapshot)

The 21 identifiers below are the snapshot the Rust WP-K port implements;
`packages/app/src/shared/mcp-detector-registry.ts` is the live registry and has
since grown past this port. `trace clients status|update|disconnect|prompts`
mirror `src/cli/clients.ts`.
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
  (header `v0.6.17`); install writes atomically with 0755 and a UTF-8 BOM for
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
  sidecar (`bin/.trace-mcp-launcher.json`: `schema: 1`,
  `kind: "trace-mcp-launcher"`, `version: "0.7.0"`, `target`, `sha256`,
  `installedAt`; mode 0600). The sidecar hashes the installed native binary
  (on Windows, `trace-mcp-launcher.exe` behind the `trace.cmd` delegator).
  `check_launcher_file` reports `ok | missing | dangling_symlink | not_a_file |
  not_executable | broken_interpreter | broken_delegate | unmanaged_binary |
  foreign | unchecked`. `trace launcher status --json` exposes shim/config
  paths, health check, installed version, config, engine, `effectiveEngine`,
  `kind`/`native` (native vs shim/missing/foreign), rust binary path, legacy
  delegator state, sidecar and `last_init_version.txt` drift.
- Native launcher (`trace-mcp-launcher`, `launcher_route.rs`):
  - Same canonical path: POSIX `$TRACE_MCP_HOME/bin/trace` is the native
    binary; Windows `bin/trace.cmd` is a delegating wrapper (header marker
    `trace-mcp-launcher v0.7.0`) that execs `bin/trace-mcp-launcher.exe`.
    `TRACE_MCP_LAUNCHER_BIN` overrides the source binary for installers.
  - Routing: server invocations (`serve`, `serve-http`, `--preset` forms, no
    args) exec the Rust engine when the resolved engine is `rust`, or `auto`
    with a usable binary; otherwise `node dist/cli.js` exactly as the shell
    shim did, including the daemon-aware `dist/proxy.js` fast path for plain
    `serve` when the daemon port (`TRACE_MCP_DAEMON_PORT`, default 3741) is
    open. Non-server invocations (`init`, `clients`, `daemon`, `status`,
    `upgrade`, `index`, …) always delegate to the TypeScript CLI CLI. `engine=rust`
    without a usable binary falls back to TS and records the fallback in
    `launcher.log`. `launcher status`/`launcher path` are handled in-process
    by the native launcher (the TS CLI has no `launcher` command), so they
    stay available even when Node is broken.
  - Rust binary resolution precedence: `TRACE_MCP_RUST_BIN` →
    `TRACE_MCP_RUST_CLI`/`TRACE_RUST_CLI` (env) → persisted `launcher.env`
    `TRACE_MCP_RUST_CLI` → sibling of the running launcher
    (`bin/trace-mcp[(.exe)]`) → optional-package/ bundled-payload layouts
    rooted at the launcher env's CLI path (`node_modules/@trace-mcp/cli-<label>/bin/trace-mcp`,
    `<pkg>/bin/trace-mcp`) and the launcher home. A candidate that resolves to
    the launcher binary itself (`trace` vs `trace-mcp`) is ignored, so the
    launcher can never exec itself.
  - Home/env: `TRACE_MCP_HOME` → `TRACE_MCP_DATA_DIR` → `TRACE_HOME` →
    sibling-of-exe layout (`bin/../launcher.env` present) → `~/.trace` →
    `~/.trace-mcp`; children receive `TRACE_MCP_HOME`/`TRACE_MCP_DATA_DIR`
    pointing at the resolved home, while `TRACE_HOME` and all other env vars
    pass through unchanged.
  - Diagnostics: every invocation appends a timestamped `route:` line plus
    `exec(rust)`/`exec(ts)` or `ERROR:` to `$TRACE_MCP_HOME/launcher.log`
    (single rotation to `launcher.log.1` at `TRACE_MCP_LOG_MAX_BYTES`,
    default 5 MiB; logging failures never abort routing). Missing node/CLI
    exits 127 with a recovery message on stderr.
  - TS fallback runtime: `TRACE_MCP_NODE_OVERRIDE` then `launcher.env`'s
    `TRACE_MCP_NODE` are trusted without a version probe; PATH / standard
    prefixes are probed for Node ≥ `TRACE_MCP_NODE_MIN_MAJOR` (default 22)
    and `dist/cli.js` is discovered from `pkg-roots`, the Node prefix, or
    standard global prefixes (`TRACE_MCP_CLI_OVERRIDE` first).
  - Installers (`trace init` Rust/TS, `trace upgrade`, npm postinstall and
    the desktop app) install the native launcher + sidecar when the binary
    ships in the package/payload, upgrading a v0.6.17 shim in place and
    refusing to overwrite an unowned file; without a native binary they keep
    installing the shell shim. Engine keys written by postinstall/app are
    preserved by `trace init`/`upgrade` (a persisted `ts` opt-out stays `ts`).
  - Shell/PowerShell shims (`hooks/trace-mcp-launcher.sh`/`.ps1`, `v0.6.17`):
    the fallback when no native binary is available. They apply the same
    engine precedence (`TRACE_MCP_NO_RUST=1` → env `TRACE_MCP_ENGINE` /
    `TRACE_ENGINE` → persisted `TRACE_MCP_ENGINE`/`TRACE_ENGINE` → `ts`),
    server-invocation classification and Rust-binary candidate order, and
    exclude the shim itself by inode/path (the legacy `bin/trace-mcp -> trace`
    symlink would otherwise loop). A resolved `rust`/`auto` with a usable
    binary execs Rust before any Node probe; if that exec fails after the file
    checks (wrong architecture, corrupt binary, missing interpreter/loader, or
    an executable override that is not the engine), the shims log a WARN and
    fall through to the Node path — the session is never lost. Everything else
    continues to Node with the same daemon-aware `dist/proxy.js` fast path.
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
| `scripts/postinstall-control-plane.mjs` (modified) | Engine-aware packaging hook per spec §4.5: reads env/persisted engine selection; `ts` (default) keeps the exact legacy `launcher.env` shape; `auto`/`rust` appends `TRACE_MCP_ENGINE` + `TRACE_MCP_RUST_CLI`/`VERSION` when the optional `@trace-mcp/cli-<target>` binary exists, and `TRACE_MCP_LAUNCHER_VERSION` when the optional package ships `bin/trace-mcp-launcher`; installs that native launcher + sidecar (upgrading a v0.6.17 shim), otherwise preserves a verified native launcher or writes the shell shim; `ts` clears stale engine/Rust keys and restores the shell shim |
| `src/init/launcher.ts` (modified) | `trace init`/`trace upgrade` installer: installs the native launcher from `TRACE_MCP_LAUNCHER_BIN`, `<pkg>/bin/`, or the optional `@trace-mcp/cli-<target>/bin/trace-mcp-launcher` package; writes the ownership sidecar; preserves engine/rust keys and passes them through `writeLauncherConfig`; falls back to the shell shim without a native binary |
| `packages/app/src/main/daemon-install.ts` (modified) | Desktop app takeover installs `server/bin/trace-mcp-launcher(.exe)` from the payload (sidecar, Windows `.cmd` delegator) and writes `TRACE_MCP_ENGINE=auto`, `TRACE_MCP_RUST_CLI`, `TRACE_MCP_RUST_VERSION` and `TRACE_MCP_LAUNCHER_VERSION` beside the existing `TRACE_*`/`TRACE_MCP_*` node/cli/version keys; falls back to the payload's `hooks/` shim when the payload has no native launcher |
| `.github/workflows/release.yml` (modified) | `build-app-mac` and `build-app-win` build `--bin trace --bin trace-mcp-launcher` per target and copy `trace-mcp-launcher(.exe)` into `build/rust-binaries/<label>/` beside `trace-mcp(.exe)`; macOS signs both with `sign-rust.mjs` |

`stage-server.mjs`, `rust-package-matrix.mjs`, `stage-npm-publish.mjs` and
`verify-npm-stage.mjs` already handle the second binary (`bin/trace-mcp-launcher`
in the payload, its WP-K symlink and the platform npm packages), so the
release jobs above are the only staging gap that had to be wired.

Remaining gated pieces: `ci.yml`, `verify-release-assets.mjs`,
`release-please-config.json`, `package.json` scripts, `electron-builder.yml`
and the npm publish job / Windows Authenticode provider are unchanged.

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
   keys only. The native `trace-mcp-launcher` binary implements engine
   selection, routing, logging and TS fallback in Rust; the embedded
   shell/PowerShell shims (`v0.6.17`) apply the same routing for server
   invocations when no native binary ships: `rust`, or `auto` with a usable
   Rust binary, execs the Rust engine directly (no Node needed); only a
   resolved `ts`, `auto` with no usable binary, or an exec that fails after the
   checks falls through to Node — including the `dist/proxy.js` daemon fast
   path — with a WARN in `launcher.log`.
9. **Native launcher**: the `trace-mcp-launcher` binary (`bin/trace-mcp-launcher`,
   version `0.7.0`, ownership sidecar with `schema: 1`, `kind`, `version`,
   `target`, `sha256`, `installedAt`) is implemented and installed by the
   Rust/TS init, npm postinstall and desktop app. Upgrades replace a v0.6.17
   shim cleanly; foreign files are refused. Remaining: Windows Authenticode
   signing and wiring the native binary into the npm publish release job.
10. **Packaging/signing gaps**: Windows Authenticode provider/signing is not
    implemented (requires the protected release environment per spec §6.2);
    the Windows app build ships the native launcher unsigned, while the macOS
    app build signs it with `sign-rust.mjs` alongside the Rust engine. npm
    publishing and release-asset gate updates remain gated. Raw Mach-O
    archives are signed but not stapled (notarization remains the app/DMG
    flow).

## 6. Tests and fixtures

```bash
cd rust
cargo test -p trace-cli                                   # units + CLI + packaging scripts
cargo test -p trace-cli --lib launcher_route::            # routing/engine unit tests
cargo test -p trace-cli --test launcher_route             # native binary routing E2E (stub engines)
cargo test -p trace-cli --test clients_snapshots          # per-format snapshots
UPDATE_WPK_SNAPSHOTS=1 cargo test -p trace-cli --test clients_snapshots  # refresh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings

# TypeScript installers + app payload
npx vitest run tests/init/launcher-native.test.ts tests/scripts/rust-engine-selection.test.ts
cd packages/app && npx vitest run src/main/__tests__/daemon-install.test.ts
```

Fixtures:

- `rust/fixtures/contracts/wp-k-client-config-matrix.json` — compatibility
  matrix contract (21-client WP-K snapshot, scope classes, launcher keys, deviations,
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
- `rust/crates/trace-cli/tests/launcher_route.rs` — runs the built
  `trace-mcp-launcher` with stubbed Rust/Node scripts in temp homes: engine
  precedence (`auto`/`rust`/`ts`/invalid/`NO_RUST=1`/default), missing-binary
  fallback with log lines, non-server delegation, env/argv passthrough,
  proxy fast path, `launcher status|path` native handling (native vs shim,
  effective engine), home derivation from the executable layout, log rotation
  and missing node/cli exit 127.
