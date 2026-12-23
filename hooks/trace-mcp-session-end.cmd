@echo off
REM trace-mcp-session-end v0.2.0
REM trace-mcp SessionEnd hook (Windows)
REM Lightweight cleanup + journal flush. Soft budget ~5s.
REM
REM v0.2.0 (wave 5): journal lives under the shared state home
REM (TRACE_MCP_DATA_DIR -> TRACE_MCP_HOME -> TRACE_HOME -> ~/.trace, legacy
REM ~/.trace-mcp read only for migrated installs), stdin is decoded as UTF-8,
REM and the project root comes from Get-Location instead of %CD% interpolation.

setlocal enabledelayedexpansion

if "%TRACE_MCP_SESSION_END_OFF%"=="1" exit /b 0

powershell -NoProfile -Command ^
  "$ErrorActionPreference='SilentlyContinue';" ^
  "$stdin = New-Object System.IO.StreamReader([Console]::OpenStandardInput(), [System.Text.Encoding]::UTF8);" ^
  "$input_text = $stdin.ReadToEnd();" ^
  "$sessionId = '';" ^
  "if ($input_text) { try { $env_obj = $input_text | ConvertFrom-Json; $sessionId = [string]$env_obj.session_id } catch {} };" ^
  "if ($sessionId) {" ^
  "  $readsDir = Join-Path $env:TEMP ('trace-mcp-reads-' + $sessionId);" ^
  "  if (Test-Path $readsDir) { Remove-Item $readsDir -Recurse -Force -ErrorAction SilentlyContinue }" ^
  "}" ^
  "$projectRoot = (Get-Location).Path;" ^
  "$sha = [System.Security.Cryptography.SHA256]::Create();" ^
  "$hash = [System.BitConverter]::ToString($sha.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($projectRoot))).Replace('-','').Substring(0,12).ToLower();" ^
  "$raw = [string]$env:TRACE_MCP_DATA_DIR; if (-not $raw) { $raw = [string]$env:TRACE_MCP_HOME }; if (-not $raw) { $raw = [string]$env:TRACE_HOME };" ^
  "$homeDir = if ($raw) { $raw -replace '^~(?=\\|/|$)', $env:USERPROFILE } else { Join-Path $env:USERPROFILE '.trace' };" ^
  "$journalDir = Join-Path $homeDir 'sessions';" ^
  "if (-not (Test-Path $journalDir)) { New-Item -ItemType Directory -Path $journalDir -Force | Out-Null };" ^
  "$journalFile = Join-Path $journalDir ($hash + '-end.log');" ^
  "$ts = (Get-Date).ToUniversalTime().ToString('yyyy-MM-ddTHH:mm:ssZ');" ^
  "$sid = if ($sessionId) { $sessionId } else { 'unknown' };" ^
  "Add-Content -Path $journalFile -Value ($ts + \"`t\" + $sid) -Encoding UTF8 -ErrorAction SilentlyContinue"

exit /b 0
