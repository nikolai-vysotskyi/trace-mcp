@echo off
REM trace-mcp-stop v0.2.0
REM trace-mcp Stop hook (Windows)
REM Async session mining: spawns a detached `trace-mcp memory mine` and an
REM incremental `trace-mcp analytics sync` (TRA-695), then exits immediately so
REM the agent's turn completion is never blocked. The two write to different
REM databases, so they run side by side rather than chained; each gets its own
REM log file. Only the mine is covered by the single-flight lock - a concurrent
REM `analytics sync` is harmless, it re-skips every unchanged log.
REM
REM v0.2.0 (wave 5):
REM   - Resolves the modern CLI (`trace-mcp`, `trace`, `<state home>\bin\trace`,
REM     legacy ~\.trace-mcp shims) and the shared state-home precedence.
REM   - Runs through `cmd /d /s /c` with the combined redirect in a single
REM     quoted command. Start-Process cannot point -RedirectStandardOutput and
REM     -RedirectStandardError at the same file; it threw (silently swallowed by
REM     $ErrorActionPreference='SilentlyContinue'), so the Windows Stop hook
REM     never mined anything. Same bug class as POSIX BASHPID under bash 3.2.
REM   - Validates the lock PID before treating the lock as live.

setlocal enabledelayedexpansion

if "%TRACE_MCP_STOP_OFF%"=="1" exit /b 0

REM State home precedence matches src/global.ts:
REM TRACE_MCP_DATA_DIR -> TRACE_MCP_HOME -> TRACE_HOME -> ~/.trace.
set "TRACE_STATE_HOME=%TRACE_MCP_DATA_DIR%"
if not defined TRACE_STATE_HOME set "TRACE_STATE_HOME=!TRACE_MCP_HOME!"
if not defined TRACE_STATE_HOME set "TRACE_STATE_HOME=!TRACE_HOME!"
if not defined TRACE_STATE_HOME set "TRACE_STATE_HOME=%USERPROFILE%\.trace"

REM Resolve the trace-mcp CLI once (PATH first, then modern launcher shim,
REM then legacy shim).
set "TRACE_MCP_BIN="
where trace-mcp >nul 2>&1
if not errorlevel 1 set "TRACE_MCP_BIN=trace-mcp"
if not defined TRACE_MCP_BIN if exist "!TRACE_STATE_HOME!\bin\trace.cmd" set "TRACE_MCP_BIN=!TRACE_STATE_HOME!\bin\trace.cmd"
if not defined TRACE_MCP_BIN if exist "!TRACE_STATE_HOME!\bin\trace.exe" set "TRACE_MCP_BIN=!TRACE_STATE_HOME!\bin\trace.exe"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace\bin\trace.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace\bin\trace.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace\bin\trace-mcp.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace\bin\trace-mcp.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace-mcp\bin\trace-mcp.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace-mcp\bin\trace-mcp.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace-mcp\bin\trace.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace-mcp\bin\trace.cmd"
if not defined TRACE_MCP_BIN if exist "!TRACE_STATE_HOME!\bin\trace.bat" set "TRACE_MCP_BIN=!TRACE_STATE_HOME!\bin\trace.bat"
if not defined TRACE_MCP_BIN if exist "!TRACE_STATE_HOME!\bin\trace-mcp.cmd" set "TRACE_MCP_BIN=!TRACE_STATE_HOME!\bin\trace-mcp.cmd"
if not defined TRACE_MCP_BIN exit /b 0

REM Single-flight + detached background mine via PowerShell Start-Process.
REM `-WindowStyle Hidden -PassThru` avoids a console flash and lets us write
REM the PID for cooperative single-flight checking. Paths travel through
REM environment variables, so no path is embedded in the PowerShell source.
powershell -NoProfile -Command ^
  "$ErrorActionPreference='SilentlyContinue';" ^
  "$bin = [string]$env:TRACE_MCP_BIN;" ^
  "$projectRoot = (Get-Location).Path;" ^
  "$sha = [System.Security.Cryptography.SHA256]::Create();" ^
  "$hash = [System.BitConverter]::ToString($sha.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($projectRoot))).Replace('-','').Substring(0,12).ToLower();" ^
  "$lockFile = Join-Path $env:TEMP ('trace-mcp-stop-mining-' + $hash + '.pid');" ^
  "if (Test-Path $lockFile) {" ^
  "  $oldPid = (Get-Content $lockFile -ErrorAction SilentlyContinue | Select-Object -First 1);" ^
  "  $oldNum = 0;" ^
  "  if ([int]::TryParse([string]$oldPid, [ref]$oldNum) -and $oldNum -gt 0 -and (Get-Process -Id $oldNum -ErrorAction SilentlyContinue)) { exit 0 };" ^
  "  Remove-Item $lockFile -ErrorAction SilentlyContinue;" ^
  "}" ^
  "$logFile = Join-Path $env:TEMP ('trace-mcp-stop-mining-' + $hash + '.log');" ^
  "$syncLog = Join-Path $env:TEMP ('trace-mcp-stop-analytics-' + $hash + '.log');" ^
  "$mineCmd = '/d /s /c \"\"' + $bin + '\" memory mine --project \"' + $projectRoot + '\" >> \"' + $logFile + '\" 2>&1\"';" ^
  "$proc = Start-Process -FilePath $env:ComSpec -ArgumentList $mineCmd -WindowStyle Hidden -PassThru;" ^
  "if ($proc) { $proc.Id | Out-File -FilePath $lockFile -Encoding ascii -Force };" ^
  "$syncCmd = '/d /s /c \"\"' + $bin + '\" analytics sync >> \"' + $syncLog + '\" 2>&1\"';" ^
  "Start-Process -FilePath $env:ComSpec -ArgumentList $syncCmd -WindowStyle Hidden | Out-Null"

exit /b 0
