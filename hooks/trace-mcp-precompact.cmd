@echo off
REM trace-mcp-precompact v0.3.0
REM trace-mcp PreCompact hook (Windows)
REM Injects session snapshot into compacted context to prevent "compaction amnesia".
REM Reads the live snapshot file written by the running trace-mcp MCP server and
REM returns it via the systemMessage field in Claude Code's hook output schema.
REM
REM Also acts as a GC point for guard-hook per-session state dirs
REM (trace-mcp-reads-*, trace-mcp-guard-*) older than 24h.
REM
REM v0.3.0 (wave 5):
REM   - Snapshot lives under the shared state home (TRACE_MCP_DATA_DIR ->
REM     TRACE_MCP_HOME -> TRACE_HOME -> ~/.trace), with the legacy ~/.trace-mcp
REM     path read only when no override is set and the modern file is absent.
REM   - Skips a snapshot older than 10 minutes (stale session), capped at 9000
REM     characters, and emits UTF-8 JSON with proper escaping in one PowerShell
REM     call (was 4-5 processes and unescaped/multiline output).
REM
REM Install: add to ~\.claude\settings.json or .claude\settings.local.json under PreCompact
REM See README.md for setup instructions.

setlocal enabledelayedexpansion

REM --- Guard-hook state GC ---
REM Remove guard-hook per-session state dirs older than 24h (failsafe cleanup).
REM Current session's dir is protected by the 24h threshold.
powershell -NoProfile -Command "Get-ChildItem -Path $env:TEMP -Directory -Filter 'trace-mcp-reads-*' -ErrorAction SilentlyContinue | Where-Object { $_.LastWriteTime -lt (Get-Date).AddHours(-24) } | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue; Get-ChildItem -Path $env:TEMP -Directory -Filter 'trace-mcp-guard-*' -ErrorAction SilentlyContinue | Where-Object { $_.LastWriteTime -lt (Get-Date).AddHours(-24) } | Remove-Item -Recurse -Force -ErrorAction SilentlyContinue" 2>nul

powershell -NoProfile -Command ^
  "try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch {};" ^
  "$ErrorActionPreference='SilentlyContinue';" ^
  "$root = (Get-Location).Path;" ^
  "$sha = [System.Security.Cryptography.SHA256]::Create();" ^
  "$hash = [System.BitConverter]::ToString($sha.ComputeHash([System.Text.Encoding]::UTF8.GetBytes($root))).Replace('-','').Substring(0,12).ToLower();" ^
  "$raw = [string]$env:TRACE_MCP_DATA_DIR; if (-not $raw) { $raw = [string]$env:TRACE_MCP_HOME }; if (-not $raw) { $raw = [string]$env:TRACE_HOME };" ^
  "$homeDir = if ($raw) { $raw -replace '^~(?=\\|/|$)', $env:USERPROFILE } else { Join-Path $env:USERPROFILE '.trace' };" ^
  "$file = Join-Path (Join-Path $homeDir 'sessions') ($hash + '-snapshot.json');" ^
  "if (-not (Test-Path -LiteralPath $file)) {" ^
  "  if (-not $raw) { $legacy = Join-Path (Join-Path (Join-Path $env:USERPROFILE '.trace-mcp') 'sessions') ($hash + '-snapshot.json'); if (Test-Path -LiteralPath $legacy) { $file = $legacy } };" ^
  "}" ^
  "if (-not (Test-Path -LiteralPath $file)) { exit 0 };" ^
  "$fresh = ((Get-Date) - (Get-Item -LiteralPath $file).LastWriteTime).TotalSeconds;" ^
  "if ($fresh -gt 600) { exit 0 };" ^
  "$snap = Get-Content -LiteralPath $file -Raw -Encoding UTF8 | ConvertFrom-Json;" ^
  "$md = [string]$snap.markdown;" ^
  "if (-not $md) { exit 0 };" ^
  "if ($md.Length -gt 9000) { $md = $md.Substring(0, 8997) + '...' };" ^
  "@{systemMessage=$md} | ConvertTo-Json -Compress -Depth 5"

exit /b 0
