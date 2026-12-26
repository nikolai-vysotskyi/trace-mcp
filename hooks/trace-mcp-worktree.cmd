@echo off
REM trace-mcp-worktree v0.3.0
REM trace-mcp WorktreeCreate / WorktreeRemove hook (Windows)
REM
REM WorktreeCreate: ensures the *main* repo's index is ready, then exits.
REM   The serve command automatically detects the worktree and shares the
REM   main repo's DB - no separate full re-index needed.
REM
REM WorktreeRemove: asks a running daemon to drop the worktree's branch index
REM   (the copy of the main index it keeps per live worktree, GH #1481).
REM   Best-effort: no daemon, no copy, or an old daemon - nothing happens, and
REM   the daemon's own GC removes the copy once the worktree is gone. The main
REM   repo's DB is never touched.
REM
REM v0.3.0 (wave 5):
REM   - Parses the stdin envelope with PowerShell ConvertFrom-Json. The previous
REM     jq-based parser depended on jq being on PATH, which trace-mcp does not
REM     install on Windows, so EVENT/WPATH stayed empty and the hook was a no-op.
REM   - Resolves the shared state home (registry) and the modern CLI.
REM   - Implements WorktreeRemove (was a no-op with the comment only).
REM   - Launches the background index through a hidden ComSpec process so it
REM     cannot keep the hook's stdout pipe open.

setlocal enabledelayedexpansion

REM %RANDOM% is seeded per second, so parallel hooks draw the same name.
REM Claim a directory instead: md is atomic, the loser draws again.
set "TMPTRY=0"
:claim_tmp
set /a TMPTRY+=1
if %TMPTRY% GTR 50 exit /b 0
set "TMPINDIR=%TEMP%\trace-mcp-worktree-%RANDOM%-%RANDOM%"
md "%TMPINDIR%" 2>nul || goto :claim_tmp
set "TMPINPUT=%TMPINDIR%\input.json"
more > "%TMPINPUT%"

REM Extract event type
set "EVENT="
for /f "usebackq delims=" %%e in (`powershell -NoProfile -Command "try { $j = Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json; $v = $j.hook_event_name; if (-not $v) { $v = $j.event }; if ($v) { $v } } catch {}"`) do set "EVENT=%%e"
if defined CLAUDE_HOOK_EVENT set "EVENT=%CLAUDE_HOOK_EVENT%"

REM Extract worktree path (.tool_input.path, .worktree_path, .path, .cwd)
set "WPATH="
for /f "usebackq delims=" %%p in (`powershell -NoProfile -Command "try { $j = Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json; $v = $j.tool_input.path; if (-not $v) { $v = $j.worktree_path }; if (-not $v) { $v = $j.path }; if (-not $v) { $v = $j.cwd }; if ($v) { $v } } catch {}"`) do set "WPATH=%%p"

rd /s /q "%TMPINDIR%" 2>nul

if "%WPATH%"=="" exit /b 0

if "%EVENT%"=="WorktreeCreate" goto :create
if "%EVENT%"=="worktree_create" goto :create
if "%EVENT%"=="create" goto :create
if "%EVENT%"=="WorktreeRemove" goto :remove
if "%EVENT%"=="worktree_remove" goto :remove
if "%EVENT%"=="remove" goto :remove
goto :end

:create
REM State home precedence matches src/global.ts:
REM TRACE_MCP_DATA_DIR -> TRACE_MCP_HOME -> TRACE_HOME -> ~/.trace.
set "TRACE_STATE_HOME=%TRACE_MCP_DATA_DIR%"
if not defined TRACE_STATE_HOME set "TRACE_STATE_HOME=!TRACE_MCP_HOME!"
if not defined TRACE_STATE_HOME set "TRACE_STATE_HOME=!TRACE_HOME!"
if not defined TRACE_STATE_HOME set "TRACE_STATE_HOME=%USERPROFILE%\.trace"

REM Resolve the trace-mcp CLI once.
set "TRACE_MCP_BIN="
where trace-mcp >nul 2>&1
if not errorlevel 1 set "TRACE_MCP_BIN=trace-mcp"
if not defined TRACE_MCP_BIN if exist "!TRACE_STATE_HOME!\bin\trace.cmd" set "TRACE_MCP_BIN=!TRACE_STATE_HOME!\bin\trace.cmd"
if not defined TRACE_MCP_BIN if exist "!TRACE_STATE_HOME!\bin\trace.exe" set "TRACE_MCP_BIN=!TRACE_STATE_HOME!\bin\trace.exe"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace\bin\trace.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace\bin\trace.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace\bin\trace-mcp.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace\bin\trace-mcp.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace-mcp\bin\trace-mcp.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace-mcp\bin\trace-mcp.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace-mcp\bin\trace.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace-mcp\bin\trace.cmd"

REM Resolve the main repo root via git rev-parse --git-common-dir.
set "MAIN_ROOT="
set "WT_PATH=!WPATH!"
for /f "usebackq delims=" %%g in (`powershell -NoProfile -Command "$ErrorActionPreference='SilentlyContinue'; $wp = [string]$env:WT_PATH; $common = & git -C $wp rev-parse --git-common-dir 2>$null; if ($common) { $c = ([string]$common).Trim(); if (-not [System.IO.Path]::IsPathRooted($c)) { $c = Join-Path $wp $c }; $main = Split-Path -Parent $c; if ($main -and (Test-Path -LiteralPath $main)) { $main } }"`) do set "MAIN_ROOT=%%g"

if not defined MAIN_ROOT (
  REM Can't determine main root - fall back to indexing the worktree itself.
  call :index_path "!WPATH!" "--force"
  goto :end
)

REM Check if the main repo is already registered and indexed.
set "NEEDS_INDEX=1"
set "WT_MAIN_ROOT=!MAIN_ROOT!"
set "WT_REGISTRY=!TRACE_STATE_HOME!\registry.json"
if exist "!WT_REGISTRY!" call :check_registry

if "%NEEDS_INDEX%"=="1" call :index_path "!MAIN_ROOT!" ""
goto :end

:remove
REM Best-effort: ask the daemon to drop the worktree's branch index. The main
REM repo's DB is untouched. 2s budget matches the POSIX hook.
set "WT_PATH=!WPATH!"
set "WT_PORT=!TRACE_MCP_DAEMON_PORT!"
REM State home precedence matches src/global.ts (needed for the daemon token).
set "TRACE_STATE_HOME=%TRACE_MCP_DATA_DIR%"
if not defined TRACE_STATE_HOME set "TRACE_STATE_HOME=!TRACE_MCP_HOME!"
if not defined TRACE_STATE_HOME set "TRACE_STATE_HOME=!TRACE_HOME!"
if not defined TRACE_STATE_HOME set "TRACE_STATE_HOME=%USERPROFILE%\.trace"
set "WT_TOKEN=!TRACE_STATE_HOME!\daemon-token"
powershell -NoProfile -Command ^
  "$ErrorActionPreference='SilentlyContinue';" ^
  "$enc = [System.Uri]::EscapeDataString([string]$env:WT_PATH);" ^
  "$port = [string]$env:WT_PORT; if (-not $port) { $port = '3741' };" ^
  "$token = ''; try { $token = (Get-Content -LiteralPath ([string]$env:WT_TOKEN) -Raw).Trim() } catch {};" ^
  "$headers = @{}; if ($token) { $headers['X-Trace-Token'] = $token };" ^
  "try { Invoke-WebRequest -UseBasicParsing -Method Delete -Uri ('http://127.0.0.1:' + $port + '/api/projects/worktree?project=' + $enc) -Headers $headers -TimeoutSec 2 | Out-Null } catch {}"
goto :end

:check_registry
REM Sets NEEDS_INDEX=0 when registry .projects[root].lastIndexed exists.
for /f "usebackq delims=" %%v in (`powershell -NoProfile -Command "try { $r = Get-Content -LiteralPath $env:WT_REGISTRY -Raw | ConvertFrom-Json; $k = [string]$env:WT_MAIN_ROOT; $p = $r.projects.PSObject.Properties[$k]; if (-not $p) { $k2 = $k -replace '\\','/'; $p = $r.projects.PSObject.Properties[$k2] }; if ($p -and $p.Value.lastIndexed) { 'yes' } } catch {}"`) do set "NEEDS_INDEX=0"
goto :eof

:index_path
REM %1 = path to index, %2 = optional extra flag (e.g. --force).
if not defined TRACE_MCP_BIN goto :eof
set "IDX_PATH=%~1"
set "IDX_EXTRA=%~2"
powershell -NoProfile -Command ^
  "$ErrorActionPreference='SilentlyContinue';" ^
  "$bin = [string]$env:TRACE_MCP_BIN;" ^
  "$argStr = 'add \"' + [string]$env:IDX_PATH + '\"';" ^
  "if ($env:IDX_EXTRA) { $argStr = $argStr + ' ' + [string]$env:IDX_EXTRA };" ^
  "$cmd = '/d /s /c \"\"' + $bin + '\" ' + $argStr + ' --json\"';" ^
  "Start-Process -FilePath $env:ComSpec -ArgumentList $cmd -WindowStyle Hidden | Out-Null" 2>nul
goto :eof

:end
exit /b 0
