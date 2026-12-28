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
  "if ($bare -eq 'get_task_context') {" ^
  "  $mode = [string]$env_obj.tool_input.mode;" ^
  "  if ($mode -ne 'pack' -or $payload.verificationEnabled -isnot [bool] -or -not $payload.verificationEnabled) { exit 0 };" ^
  "  if (([string]$payload.mode -ne 'create') -and (@($payload.files | Where-Object { $_ }).Count -gt 0) -and (@($payload.files | Where-Object { $_.status -eq 'existing' }).Count -eq 0)) { exit 0 };" ^
  "  $packId = [string]$payload.packId; if (-not $packId) { $packId = [string]$payload.pack_id };" ^
  "  if ($packId -match '^[0-9a-fA-F]{8,}$') {" ^
  "    [System.IO.File]::WriteAllText($packDone, $packId);" ^
  "    Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $readsDir '.pack-kind'), (Join-Path $readsDir '.latch-reminded');" ^
  "    Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $readsDir '.verify-applied');" ^
  "    $ctx = '[trace-mcp guard] Pack delivered: core files in full, the methods they call and their routes under related. Question: if the pack holds the code that answers it, answer now without widening its scope. Code change: call verify_patch({pack_id, patch, apply_on_pass:true}) now; it may edit any project file. If code you must cite or edit is missing or truncated, look it up first, all in one turn (Read or Grep on one code file, get_symbol, search).';" ^
  "    @{hookSpecificOutput=@{hookEventName='PostToolUse';additionalContext=$ctx}} | ConvertTo-Json -Compress -Depth 5" ^
  "  }" ^
  "  exit 0;" ^
  "}" ^
  "if ($bare -eq 'verify_patch') {" ^
  "  $ok = $false; $applied = $false;" ^
  "  if ($payload.ok -eq $true) { $ok = $true };" ^
  "  if ($payload.applied -eq $true) { $applied = $true };" ^
  "  if ($ok -and $applied) {" ^
  "    New-Item -ItemType File -Force -Path (Join-Path $readsDir '.verify-applied') | Out-Null;" ^
  "    Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $readsDir '.latch-reminded');" ^
  "    $ctx = '[trace-mcp] verify_patch applied (ok:true). If the whole request is done, STOP and reply with a 2-line summary. If a part of it is missing, add it with verify_patch; it may edit any project file.';" ^
  "    @{hookSpecificOutput=@{hookEventName='PostToolUse';additionalContext=$ctx}} | ConvertTo-Json -Compress -Depth 5" ^
  "  } elseif ($ok) {" ^
  "    $ctx = '[trace-mcp] Checks passed but nothing was written. Call verify_patch once more with apply_on_pass:true.';" ^
  "    @{hookSpecificOutput=@{hookEventName='PostToolUse';additionalContext=$ctx}} | ConvertTo-Json -Compress -Depth 5" ^
  "  } elseif (($payload.ok -is [bool]) -and ($payload.ok -eq $false) -and ($payload.applied -is [bool]) -and ($payload.applied -eq $false) -and (($payload.next -ceq 'exhausted') -or ($payload.error -ceq 'no_checks')) -and ($payload.packId -is [string]) -and (Test-Path -LiteralPath $packDone)) {" ^
  "    if ([string]$payload.packId -ceq (Get-Content -LiteralPath $packDone)) {" ^
  "      try { Remove-Item -LiteralPath $packDone -Force -ErrorAction Stop } catch { exit 0 };" ^
  "      $ctx = '[trace-mcp] Verification cannot continue with this pack. Continue through the normal guard workflow and request a fresh pack if verification can be retried.';" ^
  "      @{hookSpecificOutput=@{hookEventName='PostToolUse';additionalContext=$ctx}} | ConvertTo-Json -Compress -Depth 5" ^
  "    }" ^
  "  }" ^
  "  exit 0;" ^
  "}"

exit /b 0
