@echo off
REM trace-mcp-reindex v0.5.0
REM trace-mcp PostToolUse auto-reindex hook (Windows)
REM Triggers incremental reindex after Edit/Write/MultiEdit on code files.
REM Runs trace-mcp index-file in the background - non-blocking.
REM
REM v0.5.0 (wave 5):
REM   - Launches `index-file` through a detached, hidden ComSpec process. The
REM     old `start /b "" cmd /c "trace-mcp index-file "%FILE_PATH%" >nul"` line
REM     nested unescaped quotes (a path with a space truncated the argument)
REM     and the child inherited the hook's stdout pipe, so the caller could
REM     block waiting for EOF. Start-Process detaches from the pipe.
REM   - Resolves the modern CLI (trace-mcp, <state home>\bin\trace, ~\.trace,
REM     legacy ~\.trace-mcp) and treats .mts/.cts as code; .mdx/.css/.scss/.sql
REM     are skipped early.
REM   - Tolerates a missing/malformed stdin payload and missing CLI silently.
REM
REM Install: add to ~\.claude\settings.json or .claude\settings.local.json under PostToolUse
REM See README.md for setup instructions.

setlocal enabledelayedexpansion

REM Read JSON from stdin into a temp file.
REM %RANDOM% is seeded per second, so parallel hooks draw the same name.
REM Claim a directory instead: md is atomic, the loser draws again.
set "TMPTRY=0"
:claim_tmp
set /a TMPTRY+=1
if %TMPTRY% GTR 50 exit /b 0
set "TMPINDIR=%TEMP%\trace-mcp-reindex-%RANDOM%-%RANDOM%"
md "%TMPINDIR%" 2>nul || goto :claim_tmp
set "TMPINPUT=%TMPINDIR%\input.json"
more > "%TMPINPUT%"

REM Get tool name from env or parse from JSON.
set "TOOL_NAME="
if defined CLAUDE_TOOL_NAME set "TOOL_NAME=%CLAUDE_TOOL_NAME%"
if not defined TOOL_NAME for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "try { $v = (Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_name; if ($v) { $v } } catch {}"`) do set "TOOL_NAME=%%i"

REM Only handle edit-like tools.
if /i not "%TOOL_NAME%"=="Edit" if /i not "%TOOL_NAME%"=="Write" if /i not "%TOOL_NAME%"=="MultiEdit" goto :done

set "FILE_PATH="
for /f "usebackq delims=" %%i in (`powershell -NoProfile -Command "try { $v = (Get-Content '%TMPINPUT%' -Raw | ConvertFrom-Json).tool_input.file_path; if ($v) { $v } } catch {}"`) do set "FILE_PATH=%%i"

if "%FILE_PATH%"=="" goto :done

REM Skip non-code files.
echo "%FILE_PATH%" | findstr /i /r "\.md$ \.mdx$ \.json$ \.jsonc$ \.yaml$ \.yml$ \.toml$ \.ini$ \.cfg$ \.env \.txt$ \.html$ \.css$ \.scss$ \.sql$ \.xml$ \.csv$ \.svg$ \.lock$ \.log$ \.sh$ \.bash$ \.zsh$ \.fish$ \.ps1$ \.bat$ \.cmd$" >nul 2>&1
if %errorlevel%==0 goto :done

REM Skip if not a recognised code file.
echo "%FILE_PATH%" | findstr /i /r "\.ts$ \.tsx$ \.mts$ \.cts$ \.js$ \.jsx$ \.mjs$ \.cjs$ \.py$ \.pyi$ \.go$ \.rs$ \.java$ \.kt$ \.kts$ \.rb$ \.php$ \.cs$ \.cpp$ \.c$ \.h$ \.hpp$ \.swift$ \.scala$ \.vue$ \.svelte$ \.astro$" >nul 2>&1
if not %errorlevel%==0 goto :done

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
if not defined TRACE_MCP_BIN goto :done

REM Reindex in the background - detached, hidden, non-blocking. FILE_PATH and
REM TRACE_MCP_BIN travel through the environment, never into the command text.
powershell -NoProfile -Command ^
  "$ErrorActionPreference='SilentlyContinue';" ^
  "$bin = [string]$env:TRACE_MCP_BIN;" ^
  "$cmd = '/d /s /c \"\"' + $bin + '\" index-file \"' + [string]$env:FILE_PATH + '\"\"';" ^
  "Start-Process -FilePath $env:ComSpec -ArgumentList $cmd -WindowStyle Hidden | Out-Null" 2>nul

:done
rd /s /q "%TMPINDIR%" 2>nul
exit /b 0
