@echo off
REM trace-mcp-pack-latch v0.5.0
REM trace-mcp PostToolUse pack-latch hook (Windows)
REM
REM Records the two one-shot moments of the pack workflow so the guard can
REM stop the loop:
REM   1. get_task_context(mode:"pack") delivered a pack (JSON carries a 16-hex
REM      packId and verificationEnabled:true): write .pack-done.
REM   2. verify_patch returned top-level ok:true and applied:true: write
REM      .verify-applied. Exhaustion or missing checks release only the matching pending pack.
REM State dir: %TEMP%\trace-mcp-reads-<session_id> (same as guard.cmd).
REM Never blocks; always exits 0. Opt-out: TRACE_MCP_PACK_LATCH_OFF=1

setlocal enabledelayedexpansion

if "%TRACE_MCP_PACK_LATCH_OFF%"=="1" exit /b 0

powershell -NoProfile -Command ^
  "try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch {};" ^
  "$ErrorActionPreference='SilentlyContinue';" ^
  "$stdin = New-Object System.IO.StreamReader([Console]::OpenStandardInput(), [System.Text.Encoding]::UTF8);" ^
  "$input_text = $stdin.ReadToEnd();" ^
  "if (-not $input_text) { exit 0 };" ^
  "try { $env_obj = $input_text | ConvertFrom-Json } catch { exit 0 };" ^
  "$tool = [string]$env_obj.tool_name;" ^
  "if ($tool -notmatch '^(mcp__trace__|mcp__trace-mcp__|mcp__plugin_trace-mcp_trace__)') { exit 0 };" ^
  "$bare = $tool -replace '^.*__','';" ^
  "$sid = [string]$env_obj.session_id; if (-not $sid) { $sid = 'default' };" ^
  "$readsDir = Join-Path $env:TEMP ('trace-mcp-reads-' + $sid);" ^
  "if (-not (Test-Path $readsDir)) { New-Item -ItemType Directory -Force -Path $readsDir | Out-Null };" ^
  "$packDone = Join-Path $readsDir '.pack-done';" ^
  "$resp = $env_obj.tool_response;" ^
  "$payload = $null;" ^
  "$candidates = @();" ^
  "if ($resp -is [string]) { $candidates += $resp }" ^
  "elseif ($resp) {" ^
  "  $names = @($resp.PSObject.Properties.Name);" ^
  "  if (($names -contains 'ok') -or ($names -contains 'packId') -or ($names -contains 'applied')) { $payload = $resp }" ^
  "  else { foreach ($part in @($resp.content)) { if ($part -is [string]) { $candidates += $part } elseif ($part -and $part.text) { $candidates += [string]$part.text } } }" ^
  "}" ^
  "if (-not $payload) { foreach ($c in $candidates) { try { $o = $c | ConvertFrom-Json; if ($o -is [System.Management.Automation.PSCustomObject]) { $payload = $o } } catch {} } }" ^
  "if (-not $payload) { exit 0 };" ^
  "$ctx = $null;" ^
  "if ($bare -eq 'get_task_context') {" ^
  "  if ([string]$env_obj.tool_input.mode -ne 'pack') { exit 0 };" ^
  "  $packId = [string]$payload.packId; if (-not $packId) { $packId = [string]$payload.pack_id };" ^
  "  if ($packId -notmatch '^[0-9a-fA-F]{8,}$') { exit 0 };" ^
  "  [System.IO.File]::WriteAllText($packDone, $packId);" ^
  "  $files = @($payload.files | Where-Object { $_ });" ^
  "  if (([string]$payload.mode -ne 'create') -and ($files.Count -gt 0) -and (@($files | Where-Object { $_.status -eq 'existing' }).Count -eq 0)) { $ctx = '[trace-mcp guard] None of the files you named exist. Find the right one with search or Grep; Read and Grep are open now.' }" ^
  "  elseif (($payload.verificationEnabled -is [bool]) -and $payload.verificationEnabled) { $ctx = '[trace-mcp guard] Pack delivered: core files in full, the methods they call and their routes under related. Question: if the pack holds the code that answers it, answer now without widening its scope. Code change: call verify_patch({pack_id, patch, apply_on_pass:true}) now; it may edit other source files too. If code you must cite or edit is missing or truncated, look it up in one turn; Read and Grep are open now.' }" ^
  "  else { $ctx = '[trace-mcp guard] Pack delivered. This project has no check that could verify an edit to these files, so make the change with Edit, not verify_patch. Read and Grep are open now.' }" ^
  "} elseif ($bare -eq 'verify_patch') {" ^
  "  $ok = ($payload.ok -is [bool]) -and $payload.ok; $applied = ($payload.applied -is [bool]) -and $payload.applied;" ^
  "  if ($ok -and $applied) { $ctx = '[trace-mcp] verify_patch applied (ok:true). If the whole request is done, reply with a 2-line summary now.' }" ^
  "  elseif ($ok) { $ctx = '[trace-mcp] Checks passed but nothing was written. Call verify_patch once more with apply_on_pass:true.' }" ^
  "  elseif (($payload.ok -is [bool]) -and ($payload.applied -is [bool]) -and (-not $applied) -and (($payload.next -ceq 'exhausted') -or ($payload.error -ceq 'no_checks'))) { $ctx = '[trace-mcp] This patch cannot be verified here and nothing was changed. Make the change with Edit instead.' }" ^
  "}" ^
  "if ($ctx) { @{hookSpecificOutput=@{hookEventName='PostToolUse';additionalContext=$ctx}} | ConvertTo-Json -Compress -Depth 5 }"

exit /b 0
