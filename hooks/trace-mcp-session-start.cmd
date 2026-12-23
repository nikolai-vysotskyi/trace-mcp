@echo off
REM trace-mcp-session-start v0.2.0
REM trace-mcp SessionStart hook (Windows)
REM Injects compact wake-up context (~300 tokens) at session start.
REM Soft budget ~15s; degrades silently on failure.
REM
REM v0.2.0 (wave 5): resolves the modern CLI (trace-mcp, <state home>\bin\trace,
REM ~\.trace\bin\trace, legacy ~\.trace-mcp shims), takes the project root from
REM Get-Location so apostrophes in the path cannot break the PowerShell source,
REM emits UTF-8 JSON, and reads the wake-up JSON exactly once.

setlocal enabledelayedexpansion

if "%TRACE_MCP_SESSION_START_OFF%"=="1" exit /b 0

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
if not defined TRACE_MCP_BIN if exist "!TRACE_STATE_HOME!\bin\trace-mcp.cmd" set "TRACE_MCP_BIN=!TRACE_STATE_HOME!\bin\trace-mcp.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace\bin\trace.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace\bin\trace.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace\bin\trace-mcp.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace\bin\trace-mcp.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace-mcp\bin\trace-mcp.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace-mcp\bin\trace-mcp.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace-mcp\bin\trace.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace-mcp\bin\trace.cmd"
if not defined TRACE_MCP_BIN exit /b 0

REM Run the wake-up CLI and shape the compact additionalContext envelope.
REM The CLI is bounded by a PowerShell job timeout (15s) and both paths travel
REM through environment variables, never interpolated into the command text.
powershell -NoProfile -Command ^
  "try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch {};" ^
  "$ErrorActionPreference='SilentlyContinue';" ^
  "$bin = [string]$env:TRACE_MCP_BIN;" ^
  "$root = (Get-Location).Path;" ^
  "$job = Start-Job -ScriptBlock { param($b,$r) & $b memory wake-up --project $r --json 2>$null } -ArgumentList $bin,$root;" ^
  "$json = $null;" ^
  "if (Wait-Job $job -Timeout 15) { $json = Receive-Job $job } else { Stop-Job $job | Out-Null };" ^
  "Remove-Job $job -Force | Out-Null;" ^
  "if (-not $json) { exit 0 };" ^
  "try { $w = ($json | Out-String) | ConvertFrom-Json } catch { exit 0 };" ^
  "$lines = @();" ^
  "$lines += '[trace-mcp wake-up]';" ^
  "$lines += 'Project: ' + $w.project.name + ' (' + $w.project.root + ')';" ^
  "$lines += 'Decisions: ' + $w.decisions.total_active + ' active';" ^
  "if (@($w.decisions.recent).Count -gt 0) {" ^
  "  $lines += 'Recent decisions:';" ^
  "  $top = @($w.decisions.recent) | Select-Object -First 5;" ^
  "  foreach ($d in $top) {" ^
  "    $title = [string]$d.title; if ($title.Length -gt 80) { $title = $title.Substring(0,80)+'...' };" ^
  "    $link = if ($d.symbol) { ' -> ' + $d.symbol } elseif ($d.file) { ' -> ' + $d.file } else { '' };" ^
  "    $lines += '  - #' + $d.id + ' [' + $d.type + '] ' + $title + $link;" ^
  "  }" ^
  "} elseif ($w.memory.sessions_mined -gt 0) { $lines += 'No recent decisions yet -- ' + $w.memory.sessions_mined + ' sessions already mined found none. Try trace-mcp memory mine --force --min-confidence <lower> to re-examine them.' } else { $lines += 'No recent decisions yet -- run trace-mcp memory mine.' };" ^
  "$lines += 'Memory: ' + $w.memory.sessions_mined + ' sessions mined, ' + $w.memory.sessions_indexed + ' indexed, ' + $w.memory.total_decisions + ' total decisions';" ^
  "$lines += 'Tip: call get_wake_up / query_decisions for richer context.';" ^
  "if ($w.startupWatch) { $lines += $w.startupWatch.message };" ^
  "$ctx = $lines -join \"`n\";" ^
  "@{hookSpecificOutput=@{hookEventName='SessionStart';additionalContext=$ctx}} | ConvertTo-Json -Compress -Depth 5"

exit /b 0
