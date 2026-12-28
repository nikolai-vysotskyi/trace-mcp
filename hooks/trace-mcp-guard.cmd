@echo off
REM trace-mcp-guard v0.18.0
REM trace-mcp PreToolUse guard (Windows)
REM Blocks Read/Grep/Glob/Bash on source code files + Agent(Explore) subagents - redirects to trace-mcp tools.
REM Allows: non-code files, Read before Edit, safe Bash commands (git, npm, build, test).
REM
REM Mode selection (mirrors trace-mcp-guard.sh):
REM   1. <cwd>\.trace-mcp\guard-mode file (strict|coach|off)
REM   2. TRACE_MCP_GUARD_MODE env var
REM   3. strict (fresh projects are pinned strict at registration)
REM Coach is a 7-day grace period when an install-date file is present.
REM
REM Enforcement tier (TRACE_MCP_ENFORCE):
REM   advisory: allow with hint (overrides GUARD_MODE=strict)
REM   strict:   hard-deny (overrides GUARD_MODE=coach)
REM   off:      silent, always allow
REM   unset/unknown: GUARD_MODE governs
REM
REM Consultation markers: trace-mcp server writes markers when tools access files.
REM If a marker exists, Read is allowed immediately.
REM
REM Repeat-read dedup (v0.6.0): tracks per-session allowed reads of each code file.
REM After 2 allowed reads of an unchanged file, subsequent reads are denied with a
REM redirect to get_symbol/get_outline. Edits (mtime change) reset the counter.
REM
REM Install: add to ~\.claude\settings.json or .claude\settings.local.json
REM See README.md for setup instructions.

setlocal enabledelayedexpansion

REM --- Mode selection ------------------------------------------------------
set "GUARD_MODE="
set "PROJECT_MODE_FILE=%CD%\.trace-mcp\guard-mode"
if exist "%PROJECT_MODE_FILE%" (
    for /f "usebackq tokens=1" %%i in ("%PROJECT_MODE_FILE%") do if not defined GUARD_MODE set "GUARD_MODE=%%i"
)
if not defined GUARD_MODE if defined TRACE_MCP_GUARD_MODE set "GUARD_MODE=%TRACE_MCP_GUARD_MODE%"
if not defined GUARD_MODE set "GUARD_MODE=strict"
if /i not "%GUARD_MODE%"=="strict" if /i not "%GUARD_MODE%"=="coach" if /i not "%GUARD_MODE%"=="off" set "GUARD_MODE=strict"

REM Coach expires after 7 days when an install-date file exists.
set "INSTALL_DATE_FILE=%CD%\.trace-mcp\install-date"
if /i "%GUARD_MODE%"=="coach" if exist "%INSTALL_DATE_FILE%" call :coach_expire
if /i "%GUARD_MODE%"=="off" exit /b 0

REM --- Enforcement tier ----------------------------------------------------
REM Read TRACE_MCP_ENFORCE; unset/unknown -> GUARD_MODE governs.
set "ENFORCE_TIER="
if defined TRACE_MCP_ENFORCE (
    if /i "%TRACE_MCP_ENFORCE%"=="advisory" set "ENFORCE_TIER=advisory"
    if /i "%TRACE_MCP_ENFORCE%"=="strict"   set "ENFORCE_TIER=strict"
    if /i "%TRACE_MCP_ENFORCE%"=="off"      set "ENFORCE_TIER=off"
)
if /i "%ENFORCE_TIER%"=="off" exit /b 0

REM Read JSON from stdin into a temp file
REM %RANDOM% is seeded per second, so parallel hooks draw the same name.
REM Claim a directory instead: md is atomic, the loser draws again.
set "TMPTRY=0"
:claim_tmp
set /a TMPTRY+=1
if %TMPTRY% GTR 50 exit /b 0
set "TMPINDIR=%TEMP%\trace-mcp-guard-%RANDOM%-%RANDOM%"
md "%TMPINDIR%" 2>nul || goto :claim_tmp
set "TMPINPUT=%TMPINDIR%\input.json"
more > "%TMPINPUT%"

REM Get tool name from env or parse from JSON
if defined CLAUDE_TOOL_NAME (
    set "TOOL_NAME=%CLAUDE_TOOL_NAME%"
) else (
    for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "try { $v = (Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_name; if ($v) { $v } } catch {}" 2^>nul`) do set "TOOL_NAME=%%i"
)

if "%TOOL_NAME%"=="" goto :allow

REM Extract session id once - needed by .md doc-tour helper and the code-file branch.
set "SESSION_ID=default"
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "try { (Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).session_id } catch { 'default' }"`) do set "SESSION_ID=%%i"
if not defined SESSION_ID set "SESSION_ID=default"

REM Per-session state dir shared with pack-latch.cmd and user-prompt-submit.cmd.
set "READS_DIR=%TEMP%\trace-mcp-reads-%SESSION_ID%"
set "PACK_DONE_FILE=%READS_DIR%\.pack-done"
set "VERIFY_APPLIED_FILE=%READS_DIR%\.verify-applied"
set "LATCH_REMINDED_FILE=%READS_DIR%\.latch-reminded"
set "EDIT_INTENT_FILE=%READS_DIR%\.edit-intent"
set "TRACE_PACK_HINT=[trace-mcp guard] Pack delivered: core files in full, the methods they call and their routes under related. Question: if the pack holds the code that answers it, answer now without widening its scope. Code change: call verify_patch({pack_id, patch, apply_on_pass:true}) now; it may edit any project file. If code you must cite or edit is missing or truncated, look it up first, all in one turn (Read or Grep on one code file, get_symbol, search)."
set "TRACE_DONE_HINT=[trace-mcp guard] verify_patch already applied (ok:true). If the whole request is done, STOP and reply with a 2-line summary. If a part of it is missing, add it with verify_patch; it may edit any project file."

REM Trace MCP tool names: one-shot latches + pack budget rewrite.
set "IS_TRACE_TOOL=0"
if /i "!TOOL_NAME:~0,12!"=="mcp__trace__" set "IS_TRACE_TOOL=1"
if /i "!TOOL_NAME:~0,16!"=="mcp__trace-mcp__" set "IS_TRACE_TOOL=1"
if /i "!TOOL_NAME:~0,29!"=="mcp__plugin_trace-mcp_trace__" set "IS_TRACE_TOOL=1"
if "!IS_TRACE_TOOL!"=="1" goto :trace_tool

REM One-shot latches for native tools: after a delivered pack or an applied
REM verify_patch stop native exploration/editing too.
if not exist "%VERIFY_APPLIED_FILE%" goto :latch_check_pack
call :latch_reminder
if "!LATCH_OPEN!"=="1" goto :latch_check_done
call :deny "!TRACE_DONE_HINT!" ""
goto :cleanup
:latch_check_pack
if not exist "%PACK_DONE_FILE%" goto :latch_check_done
set "RECOVERY_OK=0"
for %%t in (Read Grep) do if /i "%TOOL_NAME%"=="%%t" call :pack_recovery
if "!RECOVERY_OK!"=="1" goto :allow
call :latch_reminder
if "!LATCH_OPEN!"=="1" goto :latch_check_done
call :deny "!TRACE_PACK_HINT!" ""
goto :cleanup
:latch_check_done

REM StateEngine discovery hint (TRA-763) - parity with trace-mcp-guard.sh.
REM TRA-724 put the break-even for the trace_state_* loop at turns 25-28; from
REM turn 30 on, 667 of 669 real sessions came out ahead on billed tokens. The
REM seven schemas stay off the default `minimal` preset, which leaves the
REM feature unreachable in exactly those long sessions - so nudge once.
call :state_hint
if "%STATE_HINT_FIRED%"=="1" goto :cleanup

REM --- Read ---
if /i not "%TOOL_NAME%"=="Read" goto :check_grep

for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "(Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.file_path"`) do set "FILE_PATH=%%i"

REM Targeted pre-Edit reads (offset or limit present) - always allow even under strict.
REM Read-before-Edit is a mandatory workflow step; blocking it breaks safe code edits.
set "READ_OFFSET="
set "READ_LIMIT="
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "try { $v=(Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.offset; if ($null -ne $v) { $v } else { '' } } catch { '' }"`) do set "READ_OFFSET=%%i"
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "try { $v=(Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.limit; if ($null -ne $v) { $v } else { '' } } catch { '' }"`) do set "READ_LIMIT=%%i"
if defined READ_OFFSET goto :allow
if defined READ_LIMIT  goto :allow

REM Extension of the target file, compared directly below. The quoted
REM `echo "%FILE_PATH%" | findstr "\.ts$"` never matched: the closing quote
REM defeated the $ anchor, so every code Read fell through to allow.
set "FILE_EXT="
for %%E in ("%FILE_PATH%") do set "FILE_EXT=%%~xE"

REM Block .env files (example/template variants are exempt - placeholders only)
call :is_env_example "%FILE_PATH%"
if "%ENV_EXAMPLE%"=="0" (
    echo "%FILE_PATH%" | findstr /i /r "\.env" >nul 2>&1
    if !errorlevel!==0 (
        set "REL_PATH=%FILE_PATH%"
        call :deny "Use get_env_vars for .env files - it masks sensitive values (passwords, API keys, tokens)." "trace-mcp alternatives: get_env_vars to list keys + types without exposing secrets. Template files like .env.example/.env.sample are allowed."
        goto :cleanup
    )
)

REM Allow non-code, non-.md files (json, yaml, etc.) unconditionally.
set "NON_CODE_EXT="
for %%E in (.json .jsonc .yaml .yml .toml .ini .cfg .txt .html .xml .csv .svg .lock .log .sh .bash .zsh .fish .ps1 .bat .cmd) do if /i "!FILE_EXT!"=="%%E" set "NON_CODE_EXT=1"
if defined NON_CODE_EXT goto :allow

REM .md special-case: allow, but watch for "Second Brain" doc-tour patterns
REM (per-feature .md docs co-located with code under src/, packages/, etc.).
REM The helper either exits silently (clean allow) or writes a full
REM PreToolUse JSON with additionalContext (hint, still allowed).
if /i "!FILE_EXT!"==".md" (
    set "TMG_FILE=%FILE_PATH%"
    set "TMG_SESSION=%SESSION_ID%"
    set "TMG_ROOT=%CD%"
    if exist "%~dp0trace-mcp-guard-md-tour.ps1" (
        powershell -NoProfile -ExecutionPolicy Bypass -File "%~dp0trace-mcp-guard-md-tour.ps1"
    )
    goto :cleanup
)

REM Allow files in non-source dirs
echo "%FILE_PATH%" | findstr /i /r "node_modules\\ vendor\\ dist\\ build\\ \.git\\" >nul 2>&1
if %errorlevel%==0 goto :allow

REM Block code file reads - redirect to trace-mcp
set "CODE_EXT="
for %%E in (.ts .tsx .mts .cts .js .jsx .mjs .cjs .py .pyi .go .rs .java .kt .kts .rb .php .cs .cpp .c .h .hpp .swift .scala .vue .svelte .astro) do if /i "!FILE_EXT!"=="%%E" set "CODE_EXT=1"
if not defined CODE_EXT goto :allow

REM Delegate repeat-read dedup + consultation marker + deny-marker cycle to PowerShell helper.
REM The helper lives next to this .cmd and is installed by trace-mcp init/upgrade.
set "TMG_SCRIPT=%~dp0trace-mcp-guard-read.ps1"
if not exist "%TMG_SCRIPT%" goto :legacy_read_path

set "TMG_FILE=%FILE_PATH%"
set "TMG_SESSION=%SESSION_ID%"
set "TMG_ROOT=%CD%"
set "TMG_OFFSET=%READ_OFFSET%"
set "TMG_LIMIT=%READ_LIMIT%"

set "DECISION="
for /f "usebackq delims=" %%d in (`powershell -NoProfile -ExecutionPolicy Bypass -File "%TMG_SCRIPT%"`) do set "DECISION=%%d"

if "%DECISION%"=="ALLOW" goto :allow

if /i "%DECISION:~0,6%"=="LIMIT:" (
    set "PREV_COUNT=%DECISION:~6%"
    call :deny "Already read %FILE_PATH% !PREV_COUNT!x this session - use get_symbol/get_outline instead of re-reading." "trace-mcp alternatives: get_symbol, get_outline, get_context_bundle, get_feature_context. Counter resets automatically on Edit/Write."
    goto :cleanup
)

if /i "%DECISION%"=="DENY_FIRST" (
    call :nav_hit
    if "!NAV_BELOW!"=="1" goto :allow
    call :deny "Use trace-mcp for code reading - it returns only what you need, saving tokens." "trace-mcp alternatives: get_outline, get_symbol, search, get_feature_context. If you need full file content before editing, retry Read - it will be allowed."
    goto :cleanup
)

REM Unknown / empty decision -> fall through to legacy path.

:legacy_read_path
REM Fallback: if the PowerShell helper is missing (corrupted install), use the
REM pre-v0.6.0 logic (consultation marker + deny-marker cycle, no dedup).
for /f "usebackq delims=" %%h in (`powershell -NoProfile -Command "[System.BitConverter]::ToString([System.Security.Cryptography.SHA256]::Create().ComputeHash([System.Text.Encoding]::UTF8.GetBytes('%CD%'))).Replace('-','').Substring(0,12).ToLower()"`) do set "PROJ_HASH=%%h"
set "REL_FOR_HASH=%FILE_PATH%"
set "REL_FOR_HASH=!REL_FOR_HASH:%CD%\=!"
set "REL_FOR_HASH=!REL_FOR_HASH:\=/!"
for /f "usebackq delims=" %%h in (`powershell -NoProfile -Command "[System.BitConverter]::ToString([System.Security.Cryptography.SHA256]::Create().ComputeHash([System.Text.Encoding]::UTF8.GetBytes('!REL_FOR_HASH!'))).Replace('-','').ToLower()"`) do set "FILE_HASH=%%h"
REM State home precedence matches src/global.ts:
REM TRACE_MCP_DATA_DIR -> TRACE_MCP_HOME -> TRACE_HOME -> ~/.trace.
REM %TEMP% is the pre-TRA-869 location and is still checked because the
REM server writes both while old hooks exist.
set "TRACE_STATE_HOME=%TRACE_MCP_DATA_DIR%"
if not defined TRACE_STATE_HOME set "TRACE_STATE_HOME=!TRACE_MCP_HOME!"
if not defined TRACE_STATE_HOME set "TRACE_STATE_HOME=!TRACE_HOME!"
if not defined TRACE_STATE_HOME set "TRACE_STATE_HOME=%USERPROFILE%\.trace"
if exist "!TRACE_STATE_HOME!\status\trace-mcp-consulted-!PROJ_HASH!\!FILE_HASH!" goto :allow
if exist "%TEMP%\trace-mcp-consulted-!PROJ_HASH!\!FILE_HASH!" goto :allow

set "DENY_DIR=%TEMP%\trace-mcp-guard-%SESSION_ID%"
if not exist "%DENY_DIR%" mkdir "%DENY_DIR%" 2>nul
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "[System.BitConverter]::ToString([System.Security.Cryptography.SHA256]::Create().ComputeHash([System.Text.Encoding]::UTF8.GetBytes('%FILE_PATH%'))).Replace('-','').ToLower()"`) do set "MARKER_HASH=%%i"
set "DENY_MARKER=%DENY_DIR%\%MARKER_HASH%"

if exist "%DENY_MARKER%" (
    del "%DENY_MARKER%" 2>nul
    goto :allow
)
echo.> "%DENY_MARKER%"

call :nav_hit
if "!NAV_BELOW!"=="1" goto :allow
call :deny "Use trace-mcp for code reading - it returns only what you need, saving tokens." "trace-mcp alternatives: get_outline, get_symbol, search, get_feature_context. If you need full file content before editing, retry Read - it will be allowed."
goto :cleanup

:check_grep
REM --- Grep ---
if /i not "%TOOL_NAME%"=="Grep" goto :check_glob

for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "(Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.path"`) do set "GREP_PATH=%%i"
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "(Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.glob"`) do set "GREP_GLOB=%%i"
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "(Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.type"`) do set "GREP_TYPE=%%i"

REM Block grep on .env files (example/template variants are exempt)
call :is_env_example "%GREP_GLOB%"
set "GLOB_IS_EXAMPLE=%ENV_EXAMPLE%"
if "%GLOB_IS_EXAMPLE%"=="0" (
    echo "%GREP_GLOB%" | findstr /i /r "\.env" >nul 2>&1
    if !errorlevel!==0 (
        call :deny "Use get_env_vars for .env files - it masks sensitive values." "trace-mcp alternatives: get_env_vars with pattern filter. Template files like .env.example/.env.sample are allowed."
        goto :cleanup
    )
)
call :is_env_example "%GREP_PATH%"
if "%ENV_EXAMPLE%"=="0" (
    echo "%GREP_PATH%" | findstr /i /r "\.env" >nul 2>&1
    if !errorlevel!==0 (
        call :deny "Use get_env_vars for .env files - it masks sensitive values." "trace-mcp alternatives: get_env_vars with pattern filter. Template files like .env.example/.env.sample are allowed."
        goto :cleanup
    )
)

REM Allow grep on non-code file types
echo "%GREP_GLOB%" | findstr /i /r "\.md \.json \.ya*ml \.toml \.txt \.html \.xml \.csv \.cfg \.ini \.lock \.log" >nul 2>&1
if %errorlevel%==0 goto :allow

REM Allow grep on non-code type filter
if /i "%GREP_TYPE%"=="md" goto :allow
if /i "%GREP_TYPE%"=="json" goto :allow
if /i "%GREP_TYPE%"=="yaml" goto :allow
if /i "%GREP_TYPE%"=="toml" goto :allow
if /i "%GREP_TYPE%"=="xml" goto :allow
if /i "%GREP_TYPE%"=="html" goto :allow
if /i "%GREP_TYPE%"=="csv" goto :allow

REM Allow grep on config dirs
echo "%GREP_PATH%" | findstr /i /r "node_modules vendor dist build \.git" >nul 2>&1
if %errorlevel%==0 goto :allow

for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "(Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.pattern"`) do set "PATTERN=%%i"
call :nav_hit
if "!NAV_BELOW!"=="1" goto :allow
call :deny "Use trace-mcp for code search - it understands symbols and relationships." "trace-mcp alternatives: search, find_usages, get_call_graph. Use Grep only for non-code files (.md, .json, .yaml, config)."
goto :cleanup

:check_glob
REM --- Glob ---
if /i not "%TOOL_NAME%"=="Glob" goto :check_agent

for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "(Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.pattern"`) do set "GLOB_PATTERN=%%i"

REM Block glob on .env patterns (example/template variants are exempt)
call :is_env_example "%GLOB_PATTERN%"
if "%ENV_EXAMPLE%"=="0" (
    echo "%GLOB_PATTERN%" | findstr /i /r "\.env" >nul 2>&1
    if !errorlevel!==0 (
        call :deny "Use get_env_vars for .env files - it masks sensitive values." "trace-mcp alternatives: get_env_vars to list all env vars across all .env files. Template files like .env.example/.env.sample are allowed."
        goto :cleanup
    )
)

REM Allow glob for non-code patterns
echo "%GLOB_PATTERN%" | findstr /i /r "\.md \.json \.ya*ml \.toml \.txt \.html \.xml \.csv \.cfg \.ini \.lock \.log" >nul 2>&1
if %errorlevel%==0 goto :allow

call :nav_hit
if "!NAV_BELOW!"=="1" goto :allow
call :deny "Use trace-mcp for code file discovery - it knows your project structure." "trace-mcp alternatives: get_project_map, search with file_pattern, get_outline. Use Glob only for non-code file patterns."
goto :cleanup

:check_agent
REM --- Agent / Task ---
REM Whitelist-based, parity with trace-mcp-guard.sh v0.21: Agent/Task(Explore)
REM is always denied; Agent/Task(general-purpose) is allowed only when the
REM description carries an explicit action verb. A subprocess costs ~50K
REM tokens overhead.
set "IS_AGENT_TOOL=0"
if /i "%TOOL_NAME%"=="Agent" set "IS_AGENT_TOOL=1"
if /i "%TOOL_NAME%"=="Task" set "IS_AGENT_TOOL=1"
if "!IS_AGENT_TOOL!"=="0" goto :check_write

for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "try { $v = (Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.subagent_type; if ($v) { $v } else { 'general-purpose' } } catch { 'general-purpose' }"`) do set "SUBAGENT_TYPE=%%i"
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "(Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.description"`) do set "DESCRIPTION=%%i"

REM Always block Explore agents
if /i "%SUBAGENT_TYPE%"=="Explore" (
    call :deny "Agent(Explore) wastes ~50K tokens on overhead. Use trace-mcp tools instead (~4K tokens)." "get_task_context with your exploration goal gets focused context in one call; get_feature_context finds relevant symbols; get_project_map summary_only gets project structure."
    goto :cleanup
)

if /i not "%SUBAGENT_TYPE%"=="general-purpose" goto :allow

set "DESC=%DESCRIPTION%"
set "AGENT_OK="
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "$d = [string]$env:DESC; if ($d -imatch '\b(write|writes|writing|wrote|implement|implements|implementing|implemented|build|builds|building|built|create|creates|creating|created|generate|generates|generating|generated|run|runs|running|ran|execute|executes|executing|executed|test|tests|testing|tested|deploy|deploys|deploying|deployed|publish|publishes|publishing|published|fix|fixes|fixing|fixed|refactor|refactors|refactoring|refactored|migrate|migrates|migrating|migrated|upgrade|upgrades|upgrading|upgraded|configure|configures|configuring|configured|install|installs|installing|installed|fetch|fetches|fetching|fetched|web search|search the web|plan|plans|planning|planned|review pr|review the pr|open a pr|open pr|compare|compares|comparing|compared|audit|audits|auditing|audited|benchmark|benchmarks|benchmarking|benchmarked|measure|measures|measuring|measured|verify|verifies|verifying|verified|evaluate|evaluates|evaluating|evaluated|rewrite|rewrites|rewriting|rewrote|rewritten|convert|converts|converting|converted|expand|expands|expanding|expanded|reduce|reduces|reducing|reduced|flip|flips|flipping|flipped|validate|validates|validating|validated|inspect|inspects|inspecting|inspected|add|adds|adding|added|remove|removes|removing|removed|delete|deletes|deleting|deleted|update|updates|updating|updated|enable|enables|enabling|enabled|disable|disables|disabling|disabled|wire|wires|wiring|wired|port|ports|porting|ported|extract|extracts|extracting|extracted|inline|inlines|inlining|inlined|flatten|flattens|flattening|flattened|harden|hardens|hardening|hardened|patch|patches|patching|patched|bump|bumps|bumping|bumped|rename|renames|renaming|renamed|move|moves|moving|moved|split|splits|splitting|merge|merges|merging|merged|drop|drops|dropping|dropped|introduce|introduces|introducing|introduced|replace|replaces|replacing|replaced|annotate|annotates|annotating|annotated|optimize|optimizes|optimizing|optimized|profile|profiles|profiling|profiled|debug|debugs|debugging|debugged)\b') { 'yes' }"`) do set "AGENT_OK=%%i"
if "%AGENT_OK%"=="yes" goto :allow

call :deny "Agent(general-purpose) without an explicit action verb is treated as exploration. Use trace-mcp tools instead - they cost ~4K tokens vs ~50K per agent." "get_task_context replaces exploration agents; get_feature_context finds relevant code; find_usages and get_change_impact analyze relationships; batch runs multiple lookups. For real coding work, rephrase with an action verb: add, fix, refactor, test, review, compare."
goto :cleanup

:check_write
if /i "%TOOL_NAME%"=="Write" goto :handle_write
if /i "%TOOL_NAME%"=="Edit" goto :handle_write
if /i "%TOOL_NAME%"=="MultiEdit" goto :handle_write
if /i "%TOOL_NAME%"=="NotebookEdit" goto :handle_write
goto :check_bash

:handle_write
REM Guard state is off-limits to the agent; normal edits pass.
set "GUARD_STATE="
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "try { $p = [string](Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.file_path; if ($p -match '(^|[\\/])\.trace-mcp([\\/]|$)') { 'yes' } } catch {}"`) do set "GUARD_STATE=%%i"
if /i not "!GUARD_STATE!"=="yes" goto :allow
call :deny "trace-mcp guard state (.trace-mcp/) is read-only for the agent." "Do not edit .trace-mcp/guard-mode or other guard state. Use TRACE_MCP_GUARD_MODE / TRACE_MCP_ENFORCE env or the trace-mcp app to change modes."
goto :cleanup

:check_bash
REM --- Bash ---
if /i not "%TOOL_NAME%"=="Bash" goto :allow

for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "(Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.command"`) do set "COMMAND=%%i"

REM Guard state is managed by trace-mcp, not by the agent running shell
REM commands: `echo off > .trace-mcp/guard-mode` would silently disable the
REM guard. Mirrors the POSIX GUARD_STATE_WRITE_RE and runs before the
REM safe-command allowlist so an allowlisted prefix cannot smuggle a write.
set "GUARD_STATE_BASH="
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "try { $c = [string]$env:COMMAND; if ($c -imatch '(\.trace-mcp[\\/](guard-mode|install-date))|((>|>>|tee|sed\s+-i|rm|mv|cp|touch|chmod)[^;&|]*\.trace-mcp([\\/]|[^A-Za-z0-9._-]|$))') { 'yes' } } catch {}"`) do set "GUARD_STATE_BASH=%%i"
if /i not "!GUARD_STATE_BASH!"=="yes" goto :bash_env
call :deny "trace-mcp guard state (.trace-mcp/guard-mode) is read-only for the agent." "Do not modify .trace-mcp/guard-mode or install-date. Set TRACE_MCP_GUARD_MODE / TRACE_MCP_ENFORCE in the environment or change the mode in the trace-mcp app."
goto :cleanup
:bash_env

REM Allow safe commands
echo "%COMMAND%" | findstr /i /r /c:"^git " /c:"^npm " /c:"^npx " /c:"^pnpm " /c:"^yarn " /c:"^bun " /c:"^node " /c:"^deno " /c:"^cargo " /c:"^go " /c:"^make " /c:"^mvn " /c:"^gradle " /c:"^docker " /c:"^kubectl " /c:"^helm " /c:"^terraform " /c:"^pip " /c:"^poetry " /c:"^uv " /c:"^pytest " /c:"^vitest " /c:"^jest " /c:"^phpunit " /c:"^composer " /c:"^artisan " /c:"^rails " /c:"^bundle " /c:"^mix " /c:"^dotnet " /c:"^cmake " >nul 2>&1
if %errorlevel%==0 goto :allow

REM Block bash commands targeting .env files - prevent secret leakage.
REM Example/template variants are exempt (placeholders only).
call :is_env_example "%COMMAND%"
if "%ENV_EXAMPLE%"=="0" (
    echo "%COMMAND%" | findstr /i /r "\.env" >nul 2>&1
    if !errorlevel!==0 (
        call :deny "Use get_env_vars for .env files - it masks sensitive values (passwords, API keys, tokens)." "trace-mcp alternatives: get_env_vars to list keys + types without exposing secrets. Never access .env files via shell. Template files like .env.example/.env.sample are allowed."
        goto :cleanup
    )
)

REM Block ls/dir/find on source-tree paths (code exploration disguised as listing).
REM Allows: plain `ls`/`dir`, `ls .`, `ls /tmp/...`, `dir C:\Temp`, `ls dist/`.
REM Denies: `ls src/...`, `dir packages\foo`, `find src -type f`, etc.
set "HAS_LIST=0"
echo "%COMMAND%" | findstr /i /r /c:"^ls " /c:"^dir " /c:"^find " /c:" ls " /c:" dir " /c:" find " /c:"&&ls " /c:"&&dir " /c:"&&find " /c:";ls " /c:";dir " /c:";find " /c:"|ls " /c:"|dir " /c:"|find " >nul 2>&1
if %errorlevel%==0 set "HAS_LIST=1"

set "HAS_SRC=0"
echo "%COMMAND%" | findstr /i /r /c:" src[/\\]" /c:" lib[/\\]" /c:" packages[/\\]" /c:" apps[/\\]" /c:" app[/\\]" /c:" server[/\\]" /c:" client[/\\]" /c:" pkg[/\\]" /c:" internal[/\\]" /c:" modules[/\\]" /c:" services[/\\]" /c:" pipelines[/\\]" /c:" cmd[/\\]" /c:"[/\\]src[/\\]" /c:"[/\\]lib[/\\]" /c:"[/\\]packages[/\\]" /c:"[/\\]apps[/\\]" /c:"[/\\]app[/\\]" /c:"[/\\]server[/\\]" /c:"[/\\]client[/\\]" /c:"[/\\]pkg[/\\]" /c:"[/\\]internal[/\\]" /c:"[/\\]modules[/\\]" /c:"[/\\]services[/\\]" /c:"[/\\]pipelines[/\\]" /c:"[/\\]cmd[/\\]" >nul 2>&1
if %errorlevel%==0 set "HAS_SRC=1"

set "HAS_VENDORED=0"
echo "%COMMAND%" | findstr /i /r /c:"node_modules" /c:"vendor[/\\]" /c:"dist[/\\]" /c:"build[/\\]" /c:"\.git[/\\]" /c:"target[/\\]" /c:" out[/\\]" >nul 2>&1
if %errorlevel%==0 set "HAS_VENDORED=1"

if "%HAS_LIST%"=="1" if "%HAS_SRC%"=="1" if "%HAS_VENDORED%"=="0" (
    call :nav_hit
    if "!NAV_BELOW!"=="1" goto :allow
    call :deny "Use trace-mcp instead of ls/dir/find on source-tree paths - it knows your project structure." "trace-mcp alternatives: get_project_map (structure overview), get_outline (file symbols), search with file_pattern. Use ls/dir/find only on non-source dirs (dist, build, /tmp, node_modules)."
    goto :cleanup
)

REM Block code exploration via bash
set "HAS_EXPLORE=0"
echo "%COMMAND%" | findstr /i /r "grep rg find cat head tail less more awk sed" >nul 2>&1
if %errorlevel%==0 set "HAS_EXPLORE=1"

set "HAS_CODE=0"
echo "%COMMAND%" | findstr /i /r "\.ts \.tsx \.js \.jsx \.py \.go \.rs \.java \.rb \.php \.cs \.cpp \.c \.h \.swift \.scala \.vue \.svelte" >nul 2>&1
if %errorlevel%==0 set "HAS_CODE=1"

if "%HAS_EXPLORE%"=="1" if "%HAS_CODE%"=="1" (
    call :nav_hit
    if "!NAV_BELOW!"=="1" goto :allow
    call :deny "Use trace-mcp instead of shell commands for code exploration." "trace-mcp has structured tools: search, get_symbol, get_outline, find_usages. Use Bash only for builds, tests, git, and system commands."
    goto :cleanup
)

goto :allow

REM --- Helpers ---

REM Trace MCP tools: pack/verify latches + get_task_context pack budget rewrite.
:trace_tool
REM Bare tool name = part after the last "__" (mcp__trace__verify_patch -> verify_patch).
set "TRACE_BARE=!TOOL_NAME!"
:trace_strip
set "TRACE_REST=!TRACE_BARE:*__=!"
if not "!TRACE_REST!"=="!TRACE_BARE!" (
    set "TRACE_BARE=!TRACE_REST!"
    goto :trace_strip
)
REM After verify_patch applied (ok:true+applied:true) the task is usually done.
if not exist "%VERIFY_APPLIED_FILE%" goto :trace_pack
if /i "!TRACE_BARE!"=="verify_patch" goto :allow
call :latch_reminder
if "!LATCH_OPEN!"=="1" goto :trace_budget
call :deny "!TRACE_DONE_HINT!" ""
goto :cleanup
:trace_pack
REM After a pack is delivered: only verify_patch may run. One unified note
REM covers questions (answer from the pack) and edits (verify_patch).
if not exist "%PACK_DONE_FILE%" goto :trace_budget
if /i "!TRACE_BARE!"=="verify_patch" goto :allow
set "RECOVERY_OK=0"
for %%t in (search get_symbol get_outline find_usages) do if /i "!TRACE_BARE!"=="%%t" call :pack_recovery
if "!RECOVERY_OK!"=="1" goto :allow
call :latch_reminder
if "!LATCH_OPEN!"=="1" goto :trace_budget
call :deny "!TRACE_PACK_HINT!" ""
goto :cleanup
:trace_budget
REM Rewrite get_task_context(mode:"pack"): full token_budget ceiling (the pack
REM sizes itself to the task) and JSON output when markdown.
if /i not "!TRACE_BARE!"=="get_task_context" goto :allow
set "TMG_INPUT_FILE=%TMPINPUT%"
powershell -NoProfile -Command ^
  "try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch {};" ^
  "$ErrorActionPreference='SilentlyContinue';" ^
  "try { $o = Get-Content $env:TMG_INPUT_FILE -Raw -Encoding UTF8 | ConvertFrom-Json } catch { exit 0 };" ^
  "if (-not $o) { exit 0 };" ^
  "$ti = $o.tool_input;" ^
  "if (-not $ti -or [string]$ti.mode -cne 'pack') { exit 0 };" ^
  "$ti | Add-Member -NotePropertyName token_budget -NotePropertyValue 14000 -Force;" ^
  "if ([string]$ti.output_format -ceq 'markdown') { $ti | Add-Member -NotePropertyName output_format -NotePropertyValue 'json' -Force };" ^
  "@{hookSpecificOutput=@{hookEventName='PreToolUse';updatedInput=$ti}} | ConvertTo-Json -Compress -Depth 20"
goto :cleanup

:coach_expire
REM 7-day onboarding grace: promote coach to strict once install-date expires.
set "TMG_MODE_FILE=%CD%\.trace-mcp\guard-mode"
set "TMG_INSTALL_FILE=%CD%\.trace-mcp\install-date"
set "COACH_EXPIRED="
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "try { $raw = ([string](Get-Content $env:TMG_INSTALL_FILE -TotalCount 1)).Trim(); $installed = 0; if ([long]::TryParse($raw, [ref]$installed)) { if ([DateTimeOffset]::UtcNow.ToUnixTimeSeconds() -ge ($installed + 604800)) { 'expired' } } } catch {}"`) do set "COACH_EXPIRED=%%i"
if /i not "!COACH_EXPIRED!"=="expired" goto :eof
set "GUARD_MODE=strict"
> "%TMG_MODE_FILE%" echo strict
del "%TMG_INSTALL_FILE%" 2>nul
goto :eof

REM Navigation streak gate (guard v2 - TRA-711).
REM TRA-705 measured the trace path at 1.45x the cost of a bare grep agent on a
REM single light navigation question at equal correctness, so the guard stays
REM silent until the session is actually crawling. Sets NAV_BELOW=1 while the
REM session is still under the threshold; callers allow the call when it is.
REM
REM Full parity with the POSIX gate in trace-mcp-guard.sh (TRA-757): the
REM relationship-question bypass and the rolling window are both honoured here.
REM Windows does ship a UserPromptSubmit hook (trace-mcp-user-prompt-submit.cmd)
REM and it clears .nav-streak on every new prompt, so a count that only ever
REM grew would have made the guard intervene on every navigation call for the
REM rest of the session - exactly the light-question regression the gate exists
REM to remove. State file format is shared with the POSIX hook: "count epoch".
:nav_hit
set "NAV_BELOW=0"
REM Default 1 (forcing): deny from the first native navigation call.
REM TRACE_MCP_GUARD_NAV_MIN=3 restores the old streak gate.
set "NAV_MIN=1"
if defined TRACE_MCP_GUARD_NAV_MIN set "NAV_MIN=%TRACE_MCP_GUARD_NAV_MIN%"
set /a NAV_MIN=NAV_MIN+0 >nul 2>&1
if !NAV_MIN! LEQ 1 goto :eof
set "NAV_DIR=%TEMP%\trace-mcp-reads-%SESSION_ID%"
if not exist "!NAV_DIR!" mkdir "!NAV_DIR!" >nul 2>&1
REM Relationship question in flight - intervene from the first call.
if exist "!NAV_DIR!\.nav-force" goto :eof
set "NAV_WINDOW=300"
if defined TRACE_MCP_GUARD_NAV_WINDOW set "NAV_WINDOW=%TRACE_MCP_GUARD_NAV_WINDOW%"
set /a NAV_WINDOW=NAV_WINDOW+0 >nul 2>&1
set "NAV_COUNT=0"
set "NAV_LAST=0"
if exist "!NAV_DIR!\.nav-streak" (
    for /f "usebackq tokens=1,2" %%a in ("!NAV_DIR!\.nav-streak") do (
        set "NAV_COUNT=%%a"
        set "NAV_LAST=%%b"
    )
)
set /a NAV_COUNT=NAV_COUNT+0 >nul 2>&1
set /a NAV_LAST=NAV_LAST+0 >nul 2>&1
set "NAV_NOW=0"
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "[DateTimeOffset]::UtcNow.ToUnixTimeSeconds()"`) do set "NAV_NOW=%%i"
set /a NAV_NOW=NAV_NOW+0 >nul 2>&1
if !NAV_LAST! EQU 0 (
    set "NAV_COUNT=0"
) else (
    set /a NAV_GAP=NAV_NOW-NAV_LAST
    if !NAV_GAP! GTR !NAV_WINDOW! set "NAV_COUNT=0"
)
set /a NAV_COUNT=NAV_COUNT+1 >nul 2>&1
> "!NAV_DIR!\.nav-streak" echo !NAV_COUNT! !NAV_NOW!
if !NAV_COUNT! LSS !NAV_MIN! set "NAV_BELOW=1"
goto :eof

:state_hint
REM Sets STATE_HINT_FIRED=1 (and prints the advisory JSON) on the call that
REM crosses the threshold; silent otherwise. One shot per session.
set "STATE_HINT_FIRED=0"
set "STATE_TURNS=30"
if defined TRACE_MCP_STATE_HINT_TURNS set "STATE_TURNS=%TRACE_MCP_STATE_HINT_TURNS%"
REM Garbage in the knob falls back to the default, same as the POSIX guard -
REM `set /a` would otherwise read it as 0 and silently disable the hint.
echo !STATE_TURNS!| findstr /r "^-*[0-9][0-9]*$" >nul 2>&1
if errorlevel 1 set "STATE_TURNS=30"
set /a STATE_TURNS=STATE_TURNS+0 >nul 2>&1
if !STATE_TURNS! LEQ 0 goto :eof
if /i "%TRACE_MCP_PRESET%"=="state" goto :eof
if /i "%TRACE_MCP_PRESET%"=="full" goto :eof
set "STATE_DIR=%TEMP%\trace-mcp-reads-%SESSION_ID%"
if not exist "!STATE_DIR!" mkdir "!STATE_DIR!" >nul 2>&1
if exist "!STATE_DIR!\.state-hint-emitted" goto :eof
set "STATE_COUNT=0"
if exist "!STATE_DIR!\.session-turn-count" (
    for /f "usebackq tokens=1" %%a in ("!STATE_DIR!\.session-turn-count") do set "STATE_COUNT=%%a"
)
set /a STATE_COUNT=STATE_COUNT+1 >nul 2>&1
> "!STATE_DIR!\.session-turn-count" echo !STATE_COUNT!
if !STATE_COUNT! LSS !STATE_TURNS! goto :eof
> "!STATE_DIR!\.state-hint-emitted" echo 1
set "STATE_HINT_FIRED=1"
echo {
echo   "hookSpecificOutput": {
echo     "hookEventName": "PreToolUse",
echo     "additionalContext": "[trace-mcp] This session has passed !STATE_COUNT! tool calls. Past ~30 turns the ReAct transcript is the dominant prompt cost; carrying a compact state block instead measured 67%% lower billed prompt tokens on real sessions of this length. To switch: load_tools({ tools: [\"trace_state_init\", \"trace_state_patch\", \"trace_state_get\", \"trace_state_add_dead_end\"] }), then trace_state_init with the goal and plan steps, and patch it per step instead of restating progress. Ignore this if the task is nearly done."
echo   }
echo }
goto :eof

:is_env_example
REM Sets ENV_EXAMPLE=1 if %1 contains a template-style env filename
REM (.env.example, .env.sample, .env.template, .env.dist, .env.defaults, .env.docs).
REM These are committed to git with placeholders and must not be blocked.
set "ENV_EXAMPLE=0"
echo %~1| findstr /i /c:".env.example" /c:".env.examples" /c:".env.sample" /c:".env.samples" /c:".env.template" /c:".env.templates" /c:".env.dist" /c:".env.defaults" /c:".env.default" /c:".env.docs" /c:".env.doc" >nul 2>&1
if not errorlevel 1 set "ENV_EXAMPLE=1"
goto :eof

:deny
set "REASON=%~1"
set "CONTEXT=%~2"
REM Enforcement decision matrix (parity with trace-mcp-guard.sh):
REM   ENFORCE_TIER=advisory -> allow + hint (overrides GUARD_MODE=strict)
REM   ENFORCE_TIER=strict   -> hard deny (overrides GUARD_MODE=coach)
REM   ENFORCE_TIER unset    -> GUARD_MODE: coach=soft, strict=hard
REM Labels (not parenthesized blocks) keep ")" in hint text from closing a block.
set "SHOULD_BLOCK=1"
if /i "%ENFORCE_TIER%"=="advisory" set "SHOULD_BLOCK=0"
if /i "%ENFORCE_TIER%"=="strict" set "SHOULD_BLOCK=1"
if not defined ENFORCE_TIER if /i "%GUARD_MODE%"=="coach" set "SHOULD_BLOCK=0"
if "%SHOULD_BLOCK%"=="0" goto :deny_advisory
echo {
echo   "hookSpecificOutput": {
echo     "hookEventName": "PreToolUse",
echo     "permissionDecision": "deny",
echo     "permissionDecisionReason": "%REASON%",
echo     "additionalContext": "%CONTEXT%"
echo   }
echo }
goto :eof
:deny_advisory
echo {
echo   "hookSpecificOutput": {
echo     "hookEventName": "PreToolUse",
echo     "additionalContext": "[trace-mcp guard] %REASON% %CONTEXT%"
echo   }
echo }
goto :eof

:latch_reminder
REM The latches remind once and then open, parity with trace-mcp-guard.sh.
set "LATCH_OPEN=0"
if exist "%LATCH_REMINDED_FILE%" (
    del /q "%PACK_DONE_FILE%" "%VERIFY_APPLIED_FILE%" "%LATCH_REMINDED_FILE%" 2>nul
    set "LATCH_OPEN=1"
    goto :eof
)
type nul > "%LATCH_REMINDED_FILE%" 2>nul
goto :eof

:pack_recovery
REM Three corrective lookups per pack, parity with trace-mcp-guard.sh.
REM Native reads skip the secret rules: allow one named code file only.
set "PR_NATIVE="
for %%t in (Read Grep) do if /i "%TOOL_NAME%"=="%%t" set "PR_NATIVE=1"
if defined PR_NATIVE powershell -NoProfile -Command "$t = (Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input; $p = [string]$t.file_path; if (-not $p) { $p = [string]$t.path }; if ($p -cnotmatch '\.(ts|tsx|mts|cts|js|jsx|mjs|cjs|py|pyi|go|rs|java|kt|kts|rb|php|cs|cpp|c|h|hpp|swift|scala|vue|svelte|astro)$') { exit 1 }; $i = Get-Item -LiteralPath $p -ErrorAction SilentlyContinue; if ($i -and ($i.PSIsContainer -or $i.LinkType)) { exit 1 }" >nul 2>&1
if defined PR_NATIVE if errorlevel 1 goto :eof
set "PR_ID="
for /f "usebackq delims=" %%i in ("%PACK_DONE_FILE%") do set "PR_ID=%%i"
if not defined PR_ID set "PR_ID=none"
set "PR_SAVED="
set "PR_USED=0"
if exist "%READS_DIR%\.pack-recovery" for /f "usebackq tokens=1,2" %%a in ("%READS_DIR%\.pack-recovery") do (set "PR_SAVED=%%a" & set "PR_USED=%%b")
if not "!PR_SAVED!"=="!PR_ID!" set "PR_USED=0"
if !PR_USED! GEQ 3 goto :eof
set /a PR_USED+=1
>"%READS_DIR%\.pack-recovery" echo !PR_ID! !PR_USED!
set "RECOVERY_OK=1"
goto :eof

:allow
rd /s /q "%TMPINDIR%" 2>nul
exit /b 0

:cleanup
rd /s /q "%TMPINDIR%" 2>nul
exit /b 0
