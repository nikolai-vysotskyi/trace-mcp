@echo off
REM trace-mcp-user-prompt-submit v0.8.0
REM trace-mcp UserPromptSubmit hook (Windows)
REM
REM Three jobs, in this order:
REM   0. One-shot pack flow state: reset the previous task's pack/verify latches,
REM      classify edit intent (EN + RU edit verbs, overridden by a no-change
REM      instruction) and write .edit-intent + .pack-budget (4000 for a small
REM      edit, 8000 otherwise) for the guard's get_task_context pack rewrite.
REM   1. Guard v2 routing signal (TRA-711, ported to Windows in TRA-757). Each
REM      new user prompt starts a new navigation streak, so the counter the
REM      PreToolUse guard keeps is cleared here. The prompt is also matched
REM      against relationship-question shapes ("who calls X", "what breaks if I
REM      change Y", "which tests cover Z") - the shape where TRA-705 measured
REM      trace-mcp winning; a match writes a flag that makes the guard route
REM      from the FIRST navigation call instead of waiting for the third.
REM      Both the English and the Russian shapes of the POSIX hook are matched.
REM      Two things make that work on Windows: this file stays ASCII-only (a
REM      .cmd is read in the machine's OEM codepage, so the Russian
REM      alternatives are written as .NET regex \uXXXX escapes), and stdin is
REM      decoded as UTF-8 explicitly rather than through the console codepage,
REM      so a non-ASCII prompt survives the trip.
REM   2. Injects top-3 FTS5 decision matches as additionalContext on each prompt.
REM
REM Soft budget ~10s; degrades silently.

setlocal enabledelayedexpansion

REM A missing CLI must not cost us the guard signal (job 1 needs no binary), so
REM it leaves TRACE_MCP_BIN empty and PowerShell skips job 2 instead of exiting.
set "TRACE_MCP_BIN="
where trace-mcp >nul 2>&1
if not errorlevel 1 set "TRACE_MCP_BIN=trace-mcp"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace\bin\trace.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace\bin\trace.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace\bin\trace.exe" set "TRACE_MCP_BIN=%USERPROFILE%\.trace\bin\trace.exe"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace\bin\trace-mcp.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace\bin\trace-mcp.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace-mcp\bin\trace-mcp.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace-mcp\bin\trace-mcp.cmd"
if not defined TRACE_MCP_BIN if exist "%USERPROFILE%\.trace-mcp\bin\trace.cmd" set "TRACE_MCP_BIN=%USERPROFILE%\.trace-mcp\bin\trace.cmd"

set "PROJECT_ROOT=%CD%"
set "PACK_RESET_ONLY=0"
if /i "%~n0"=="trace-mcp-pack-reset" set "PACK_RESET_ONLY=1"

REM PowerShell reads stdin (the Claude Code hook envelope), extracts the prompt,
REM runs the decisions search, and emits the additionalContext envelope.
REM Job 2 (the decisions search) runs bounded at 10s, same as the POSIX hook's
REM run_with_timeout: a stalled CLI degrades to no-context and never hangs the
REM hook. TRA-1571 saw the unbounded run block the hook for 60s on a loaded
REM Windows runner, leaving .nav-streak uncleared and failing guard-windows.
powershell -NoProfile -Command ^
  "try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch {};" ^
  "$ErrorActionPreference='SilentlyContinue';" ^
  "$stdin = New-Object System.IO.StreamReader([Console]::OpenStandardInput(), [System.Text.Encoding]::UTF8);" ^
  "$input_text = $stdin.ReadToEnd();" ^
  "if (-not $input_text) { exit 0 };" ^
  "try { $env_obj = $input_text | ConvertFrom-Json } catch { exit 0 };" ^
  "$prompt = $env_obj.prompt; if (-not $prompt) { $prompt = $env_obj.user_prompt }; if (-not $prompt) { $prompt = $env_obj.input };" ^
  "$sid = $env_obj.session_id; if (-not $sid) { $sid = 'default' };" ^
  "$navDir = Join-Path $env:TEMP ('trace-mcp-reads-' + $sid);" ^
  "Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $navDir '.pack-done'), (Join-Path $navDir '.pack-kind'), (Join-Path $navDir '.verify-applied');" ^
  "if ($env:TRACE_MCP_USER_PROMPT_OFF -eq '1') { exit 0 };" ^
  "New-Item -ItemType Directory -Force -Path $navDir | Out-Null;" ^
  "Remove-Item -Force -ErrorAction SilentlyContinue (Join-Path $navDir '.nav-streak');" ^
  "$navForce = Join-Path $navDir '.nav-force';" ^
  "$navRe = '(who (calls|uses|invokes|imports)|call(ers|ed by|[- ]graph)|what (breaks|will break|would break)|blast radius|impact of (changing|renaming|removing)|affected by|safe to (change|rename|delete|remove)|(which|what) tests|tests? (cover|covering|for)|test coverage (for|of)|all (usages|references|callers|dependents)|where is .* used|depends on this|reverse dependenc)';" ^
  "$navReRu = '(\u043a\u0442\u043e (\u0432\u044b\u0437\u044b\u0432\u0430\u0435\u0442|\u0438\u0441\u043f\u043e\u043b\u044c\u0437\u0443\u0435\u0442|\u0438\u043c\u043f\u043e\u0440\u0442\u0438\u0440\u0443\u0435\u0442)|\u0447\u0442\u043e \u0441\u043b\u043e\u043c\u0430\u0435\u0442\u0441\u044f|\u0447\u0442\u043e \u0437\u0430\u0442\u0440\u043e\u043d|\u043d\u0430 \u0447\u0442\u043e \u043f\u043e\u0432\u043b\u0438\u044f|\u043a\u0430\u043a\u0438\u0435 \u0442\u0435\u0441\u0442\u044b|\u0433\u0434\u0435 \u0438\u0441\u043f\u043e\u043b\u044c\u0437\u0443\u0435\u0442\u0441\u044f|\u043a\u0442\u043e \u0437\u0430\u0432\u0438\u0441\u0438\u0442|\u0432\u0441\u0435 (\u0432\u044b\u0437\u043e\u0432\u044b|\u0438\u0441\u043f\u043e\u043b\u044c\u0437\u043e\u0432\u0430\u043d\u0438\u044f|\u043c\u0435\u0441\u0442\u0430 \u0438\u0441\u043f\u043e\u043b\u044c\u0437\u043e\u0432\u0430\u043d\u0438\u044f))';" ^
  "if ($prompt -and ($prompt -imatch $navRe -or $prompt -imatch $navReRu)) { New-Item -ItemType File -Force -Path $navForce | Out-Null } else { Remove-Item -Force -ErrorAction SilentlyContinue $navForce };" ^
  "if (-not $prompt) { exit 0 };" ^
  "$noChangeRe = '(\u043d\u0438\u0447\u0435\u0433\u043e \u043d\u0435 \u043c\u0435\u043d[\u044f\u0438]|\u043d\u0435 \u043c\u0435\u043d[\u044f\u0438] (\u043a\u043e\u0434|\u0444\u0430\u0439\u043b|\u0444\u0430\u0439\u043b\u044b|\u043f\u0440\u043e\u0435\u043a\u0442)|\u0431\u0435\u0437 \u0438\u0437\u043c\u0435\u043d\u0435\u043d\u0438\u0439 (\u0432 )?\u043a\u043e\u0434|only (explain|answer)|do not (change|modify|edit|touch)|don.t (change|modify|edit|touch)|no (code )?changes)';" ^
  "$editWordEn = '(fix|fixes|fixed|add|adds|added|update|updates|updated|implement|implements|implemented|create|creates|created|modify|modifies|modified|change|changes|changed|refactor|refactors|refactored|rename|renames|renamed|remove|removes|removed|delete|deletes|deleted|patch|patches|patched|introduce|introduces|introduced|wire|wires|wired|extend|extends|extended|support|supports|supported|replace|replaces|replaced|make|makes|made|set|sets|ensure|ensures|ensured|move|moves|moved|return|returns|returned|allow|allows|allowed|enable|enables|enabled|disable|disables|disabled|extract|extracts|extracted|handle|handles|handled|drop|drops|dropped|register|registers|registered)';" ^
  "$editWordRu = '(\u0434\u043e\u0431\u0430\u0432|\u043f\u043e\u043f\u0440\u0430\u0432|\u0438\u0441\u043f\u0440\u0430\u0432|\u0440\u0430\u0441\u0448\u0438\u0440|\u043e\u0431\u043d\u043e\u0432|\u0441\u043e\u0437\u0434\u0430|\u0440\u0435\u0430\u043b\u0438\u0437|\u0443\u0434\u0430\u043b|\u043f\u0435\u0440\u0435\u0438\u043c\u0435\u043d|\u0438\u0437\u043c\u0435\u043d\u0438|\u043f\u043e\u043c\u0435\u043d\u044f|\u0437\u0430\u043c\u0435\u043d\u0438|\u0432\u043d\u0435\u0434\u0440|\u043d\u0430\u0441\u0442\u0440\u043e\u0439|\u043f\u043e\u0447\u0438\u043d\u0438|\u0434\u043e\u043f\u0438\u0448|\u0432\u043f\u0438\u0448|\u0441\u0434\u0435\u043b\u0430|\u0443\u0441\u0442\u0430\u043d\u043e\u0432|\u0437\u0430\u0434\u0430|\u043e\u0431\u0435\u0441\u043f\u0435\u0447|\u043f\u0435\u0440\u0435\u043c\u0435\u0441\u0442|\u0432\u0435\u0440\u043d|\u0440\u0430\u0437\u0440\u0435\u0448|\u0432\u043a\u043b\u044e\u0447|\u043e\u0442\u043a\u043b\u044e\u0447|\u0438\u0437\u0432\u043b\u0435\u0447|\u0432\u044b\u0434\u0435\u043b|\u043e\u0431\u0440\u0430\u0431\u043e\u0442|\u0443\u0431\u0435\u0440|\u0437\u0430\u0440\u0435\u0433\u0438\u0441\u0442\u0440)';" ^
  "$editStartRe = '^\s*((please|pls|kindly|can you|could you|would you|will you)\s+)?' + $editWordEn + '(\W|$)|^\s*(\u043f\u043e\u0436\u0430\u043b\u0443\u0439\u0441\u0442\u0430\s+)?' + $editWordRu;" ^
  "$editVerbRe = '(^|\W)' + $editWordEn + '(\W|$)|' + $editWordRu;" ^
  "$questionLeadRe = '^\s*((please\s+)?(explain|explains|describe|summari[sz]e|tell me|show me)|what|how|why|where|which|who|when|is|are|was|were|does|do|did|can|could|would|should|will)(\W|$)|^\s*(\u043f\u043e\u0436\u0430\u043b\u0443\u0439\u0441\u0442\u0430\s+)?(\u043e\u0431\u044a\u044f\u0441\u043d|\u0440\u0430\u0441\u0441\u043a\u0430\u0436|\u043e\u043f\u0438\u0448\u0438|\u043f\u043e\u044f\u0441\u043d\u0438)|^\s*(\u0447\u0442\u043e|\u043a\u0430\u043a|\u043f\u043e\u0447\u0435\u043c\u0443|\u0433\u0434\u0435|\u043a\u0430\u043a\u043e\u0439|\u043a\u0430\u043a\u0438\u0435|\u043a\u0442\u043e|\u043a\u043e\u0433\u0434\u0430)(\s|$)';" ^
  "$editIntent = 0;" ^
  "if ($prompt -notmatch $noChangeRe) {" ^
  "  if ($prompt -match $editStartRe) { $editIntent = 1 }" ^
  "  elseif (($prompt.Length -le 140) -and (-not $prompt.Contains('?')) -and ($prompt -notmatch $questionLeadRe) -and ($prompt -match $editVerbRe)) { $editIntent = 1 }" ^
  "}" ^
  "[System.IO.File]::WriteAllText((Join-Path $navDir '.edit-intent'), [string]$editIntent);" ^
  "$packBudget = 8000; if ($editIntent -eq 1 -and $prompt.Length -le 200 -and $prompt -notmatch '(\u0442\u0435\u0441\u0442|test|feature|\u0441\u043f\u0435\u0446\u0438\u0444)') { $packBudget = 4000 };" ^
  "[System.IO.File]::WriteAllText((Join-Path $navDir '.pack-budget'), [string]$packBudget);" ^
  "if ($env:PACK_RESET_ONLY -eq '1' -or -not $env:TRACE_MCP_BIN) { exit 0 };" ^
  "$query = ($prompt -replace \"`n\",' ').Substring(0, [Math]::Min(200, $prompt.Length));" ^
  "$job = Start-Job -ScriptBlock { param($b,$r,$q) & $b memory decisions --project $r --search $q --limit 3 --json 2>$null } -ArgumentList $env:TRACE_MCP_BIN,(Get-Location).Path,$query;" ^
  "$json = $null;" ^
  "if (Wait-Job $job -Timeout 10) { $json = Receive-Job $job } else { Stop-Job $job | Out-Null };" ^
  "Remove-Job $job -Force | Out-Null;" ^
  "if (-not $json) { exit 0 };" ^
  "try { $list = $json | ConvertFrom-Json } catch { exit 0 };" ^
  "if (-not $list -or $list.Count -eq 0) { exit 0 };" ^
  "$lines = @('[trace-mcp memory] ' + $list.Count + ' relevant decision(s) for your prompt:');" ^
  "foreach ($d in $list) {" ^
  "  $title = if ($d.title.Length -gt 100) { $d.title.Substring(0,100)+'...' } else { $d.title };" ^
  "  $content = if ($d.content -and $d.content.Length -gt 240) { $d.content.Substring(0,240)+'...' } else { $d.content };" ^
  "  $lines += '  - #' + $d.id + ' [' + $d.type + '] ' + $title;" ^
  "  if ($content) { $lines += '    ' + $content };" ^
  "  if ($d.symbol_id) { $lines += '    -> ' + $d.symbol_id }" ^
  "  elseif ($d.file_path) { $lines += '    -> ' + $d.file_path };" ^
  "}" ^
  "$lines += 'If any of these contradict the request, surface the conflict before acting.';" ^
  "$ctx = $lines -join \"`n\";" ^
  "@{hookSpecificOutput=@{hookEventName='UserPromptSubmit';additionalContext=$ctx}} | ConvertTo-Json -Compress -Depth 5"

exit /b 0
