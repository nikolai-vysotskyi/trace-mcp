#!/usr/bin/env python3
"""Existing-repo benchmark: Claude Code alone vs the trace-mcp plugin or `trace-mcp oneshot`.

  run.py self-test                 every check fails on the untouched repo and passes on a
                                   reference patch (no model calls)
  run.py run --trace DIR [...]     paired runs; every run is appended to a JSONL file
  run.py report FILE [...]         plugin tables from those files
  run.py savings FILE [...]        prefill and cost saved by the oneshot arm

DIR is a trace-mcp checkout with a build (`pnpm install && pnpm run build`).
Needs: git, node 22+, a logged-in `claude` CLI, and python3 / go / php for the checks.
Standard library only. See README.md for what is measured and what is not.
"""
import argparse
import datetime
import json
import os
import pathlib
import re
import shutil
import sqlite3
import statistics
import subprocess
import sys
import time

HERE = pathlib.Path(__file__).resolve().parent
SPEC = json.loads((HERE / "tasks.json").read_text("utf-8"))
TASKS = {task["id"]: task for task in SPEC["tasks"]}
WORK = pathlib.Path(os.environ.get("BENCH_WORK", pathlib.Path.home() / ".cache/trace-existing-repo")).resolve()
TOKEN_KEYS = ("inputTokens", "cacheReadInputTokens", "cacheCreationInputTokens", "outputTokens")


def sh(cmd, cwd=None, env=None, timeout=900):
    return subprocess.run(cmd, cwd=cwd, env=env, capture_output=True, text=True, timeout=timeout)


def must(cmd, **kwargs):
    done = sh(cmd, **kwargs)
    if done.returncode != 0:
        sys.exit(f"{' '.join(map(str, cmd))} failed:\n{(done.stdout + done.stderr)[-2000:]}")
    return done.stdout.strip()


def source(name):
    """The pinned commit, fetched once."""
    repo = SPEC["repos"][name]
    path = WORK / "sources" / name
    if not (path / ".git").exists():
        path.mkdir(parents=True)
        must(["git", "init", "-q"], cwd=path)
        must(["git", "fetch", "-q", "--depth", "1", repo["url"], repo["commit"]], cwd=path)
        must(["git", "checkout", "-q", "FETCH_HEAD"], cwd=path)
        for command in repo["setup"]:
            must(command, cwd=path)
    head = must(["git", "rev-parse", "HEAD"], cwd=path)
    if head != repo["commit"]:
        sys.exit(f"{path} is at {head}, expected {repo['commit']}")
    return path


def fresh_copy(name, base):
    """An own copy per run, with one commit so `git diff` shows the agent's work."""
    shutil.rmtree(base, ignore_errors=True)
    project = base / name
    shutil.copytree(source(name), project, symlinks=True, ignore=shutil.ignore_patterns(".git"))
    identity = ["-c", "user.name=bench", "-c", "user.email=bench@example.invalid"]
    must(["git", "init", "-q"], cwd=project)
    must(["git", "add", "-A"], cwd=project)
    must(["git", *identity, "commit", "-q", "-m", "pinned"], cwd=project)
    return project


def evaluate(task, project, answer):
    """(passed, detail). Deterministic; the agent never sees it."""
    # trace-mcp keeps its own state in .trace-mcp/; that is not a change to the code.
    changed = must(["git", "status", "--porcelain", "--", ".", ":!.trace-mcp"], cwd=project)
    if "facts" in task:
        missing = [k for k, rx in task["facts"].items() if not re.search(rx, answer, re.IGNORECASE)]
        found = len(task["facts"]) - len(missing)
        detail = f"{found}/{len(task['facts'])} facts"
        detail += f", missing: {', '.join(missing)}" if missing else ""
        detail += ", changed files" if changed else ""
        return found >= task["minFacts"] and not changed, detail
    for target, origin in task["check_files"].items():
        shutil.copyfile(HERE / origin, project / target)
    # Never read cached bytecode: an edit of equal length in the same second looks unchanged to it.
    env = {**os.environ, "PYTHONDONTWRITEBYTECODE": "1", "PYTHONPYCACHEPREFIX": str(project.parent / "no-pycache")}
    try:
        for command in task["checks"]:
            done = sh(command, cwd=project, env=env)
            if done.returncode != 0:
                return False, f"{' '.join(command)}: {(done.stdout + done.stderr).strip()[-600:]}"
    finally:
        for target in task["check_files"]:
            (project / target).unlink()
    return True, ""


def scrub(text, project):
    """Results are published: no local paths."""
    for private, public in ((str(project), "<repo>"), (str(WORK), "<work>"), (str(pathlib.Path.home()), "~")):
        text = text.replace(private, public)
    return text


def self_test(_args):
    bad = 0
    fake = [{"arm": arm, "task": "t", "model": "m", "at": at, "run": 1, "infraError": error, "totalTokens": 10}
            for arm, at, error in (("oneshot", "2", None), ("without", "1", "refused"), ("without", "2", None),
                                   ("without", "3", None), ("oneshot", "1", None))]
    assert [(a["at"], b["at"]) for a, b in savings_rows(fake, "m")[1]] == [("2", "1"), ("3", "2")]
    small = [{**r, "budget": 2000, "at": "0"} for r in fake if r["arm"] == "oneshot"]
    assert savings_rows(fake + small, "m") == savings_rows(fake, "m")
    assert [(a["at"], b["at"], b["budget"]) for a, b in savings_rows(fake + small, "m", 2000)[1]] == [
        ("2", "0", 2000), ("3", "0", 2000)]
    (WORK / "guard").mkdir(parents=True, exist_ok=True)
    (WORK / "guard/CLAUDE.md").write_text("x")
    assert str(WORK / "guard/CLAUDE.md") in leaked_instructions(WORK / "guard/below")
    shutil.rmtree(WORK / "guard")
    for task in SPEC["tasks"]:
        if task["kind"] != "edit":
            continue
        project = fresh_copy(task["repo"], WORK / "self-test" / task["id"])
        before, _ = evaluate(task, project, "")
        must(["git", "apply", str(HERE / "reference" / f"{task['id']}.patch")], cwd=project)
        after, detail = evaluate(task, project, "")
        ok = not before and after
        bad += not ok
        print(f"{'ok  ' if ok else 'FAIL'} {task['id']}: untouched {'passes' if before else 'fails'}, "
              f"reference {'passes' if after else 'fails: ' + detail}")
    shutil.rmtree(WORK / "self-test", ignore_errors=True)
    sys.exit(bool(bad))


def base_env(base):
    """The caller's environment without another Claude or trace-mcp session's settings."""
    drop = ("CLAUDE", "TRACE_", "ANTHROPIC", "AO_")
    env = {k: v for k, v in os.environ.items() if not k.startswith(drop)}
    (base / "tmp").mkdir(parents=True)
    env.update(TMPDIR=str(base / "tmp"), CLAUDE_CODE_DISABLE_AUTO_MEMORY="1",
               ENABLE_CLAUDEAI_MCP_SERVERS="false")
    return env


def add_trace(trace, base, project, env):
    """Index the project in an own data dir and return the extra CLI arguments."""
    data, bin_dir = base / "trace", base / "bin"
    data.mkdir()
    bin_dir.mkdir()
    (data / ".config.json").write_text(json.dumps(
        {"auto_update": False, "auto_spawn_daemon": False, "telemetry": {"enabled": False}}))
    launcher = bin_dir / "trace-mcp"
    launcher.write_text(f'#!/bin/sh\nexec node "{trace}/dist/cli.js" "$@"\n')
    launcher.chmod(0o755)
    env.update(TRACE_MCP_DATA_DIR=str(data), TRACE_MCP_HOME=str(data), TRACE_MCP_NO_DAEMON="1",
               TRACE_MCP_DAEMON_PORT="39999", PATH=f"{bin_dir}{os.pathsep}{env['PATH']}")
    for command in ("add", "index"):
        must([str(launcher), command, str(project)], cwd=project, env=env)
    indexed = 0
    for db in (data / "index").glob("*.db"):
        with sqlite3.connect(f"file:{db}?mode=ro", uri=True) as connection:
            indexed += connection.execute("select count(*) from files").fetchone()[0]
    if indexed == 0:
        sys.exit(f"trace-mcp indexed no files in {project}")
    # --strict-mcp-config also drops the plugin's own server entry, so repeat it here.
    server = json.loads((trace / ".claude-plugin/plugin.json").read_text("utf-8"))["mcpServers"]["trace"]
    servers = {"mcpServers": {"trace": {**server, "command": str(launcher), "args": ["serve"]}}}
    return ["--plugin-dir", str(trace), "--mcp-config", json.dumps(servers)], indexed


def oneshot_command(trace, base, env, task, model, effort):
    """`trace-mcp oneshot` through the same CLI login. It reports no cost, so a shim keeps
    the CLI's own usage record of every model call. It also puts a run id in front of the
    system prompt: without it, repeats of one task read the previous run's prompt cache and
    look several times cheaper than a first use."""
    calls = base / "calls"
    calls.mkdir()
    shim = base / "bin/claude-shim"
    shim.write_text(f'#!/bin/sh\n'
                    f'if [ "$1" = auth ]; then exec "{shutil.which("claude")}" "$@"; fi\n'
                    f'for a; do [ "$last" = --system-prompt-file ] && f=$a; last=$a; done\n'
                    f'{{ echo "Run {base.name}."; cat "$f"; }} > "{calls}/$$.txt" && mv "{calls}/$$.txt" "$f"\n'
                    f'"{shutil.which("claude")}" "$@" > "{calls}/$$.json"\n'
                    f'code=$?\ncat "{calls}/$$.json"\nexit $code\n')
    shim.chmod(0o755)
    env["TRACE_MCP_CLAUDE_BIN"] = str(shim)
    return ["node", str(trace / "dist/cli.js"), "oneshot", "--via", "claude", "--model", model,
            "--effort", effort, "--mode", "answer" if task["kind"] == "answer" else "patch",
            "--json", "--task", f"{task['prompt']}\n\n{SPEC['suffix']}"]


def parse_json(text):
    try:
        return json.loads(text)
    except ValueError:
        return {}


def oneshot_run(task, model, args, number, stamp):
    base = WORK / "runs" / f"{stamp}-{task['id']}-{model}-oneshot-{number}"
    project = fresh_copy(task["repo"], base)
    env = base_env(base)
    _, indexed = add_trace(args.trace, base, project, env)
    command = oneshot_command(args.trace, base, env, task, model, args.effort)
    command += ["--budget", str(args.budget)] if args.budget else []
    # What the product itself would do with this task (`--auto`); no model call.
    route = parse_json(sh([*command, "--decide"], cwd=project, env=env).stdout)
    started = time.time()
    try:
        done = sh(command, cwd=project, env=env, timeout=args.timeout)
        out, code = done.stdout, done.returncode
    except subprocess.TimeoutExpired:
        out, code = "", "timeout"
    result = parse_json(out)
    calls = [parse_json(f.read_text("utf-8")) for f in sorted((base / "calls").glob("*.json"))]
    usage = [u for call in calls for u in call.get("modelUsage", {}).values()]
    # One call without a usage record makes the whole run unknown, not cheaper.
    known = all(call.get("modelUsage") for call in calls) and code != "timeout"
    tokens = {key: sum(u.get(key, 0) for u in usage) if known else None for key in TOKEN_KEYS}
    refused = next((c for c in calls if c.get("is_error")), None)
    answer = result.get("answer") or ""
    passed, detail = evaluate(task, project, answer)
    packs = [parse_json(f.read_text("utf-8")) for f in (base / "trace/task_packs").glob("*.json")]
    record = {
        "task": task["id"], "arm": "oneshot", "model": model, "effort": args.effort, "run": number,
        "at": stamp, "traceVersion": args.version, "exit": code,
        "infraError": str(refused.get("result") or "refused")[:300] if refused else None,
        "passed": passed, "detail": scrub(detail, project),
        "totalTokens": sum(tokens.values()) if known else None, **tokens,
        "costUsd": round(sum(c["total_cost_usd"] for c in calls), 4) if known else None,
        "steps": len(calls), "tools": [], "traceCalls": 0, "indexedFiles": indexed,
        "seconds": round(time.time() - started, 1), "answer": scrub(answer, project),
        "diff": scrub(must(["git", "diff", "HEAD"], cwd=project)[:20000], project),
        "packFiles": [{"path": f["path"], "chars": len(f.get("content") or ""),
                       "truncated": bool(f.get("truncated"))} for p in packs for f in p.get("files", [])],
        "budget": args.budget, "route": route, "oneshot": json.loads(scrub(json.dumps(
            {k: v for k, v in result.items() if k != "answer"}), project)),
    }
    if not args.keep:
        shutil.rmtree(base, ignore_errors=True)
    return record


def one_run(task, arm, model, args, number, stamp):
    if arm == "oneshot":
        return oneshot_run(task, model, args, number, stamp)
    base = WORK / "runs" / f"{stamp}-{task['id']}-{model}-{arm}-{number}"
    project = fresh_copy(task["repo"], base)
    env = base_env(base)
    command = ["claude", "-p", "--model", model, "--effort", args.effort,
               "--setting-sources", "project,local", "--strict-mcp-config", "--no-session-persistence",
               "--output-format", "stream-json", "--verbose",
               "--allowedTools", "Bash,Read,Edit,Write,Grep,Glob,mcp__trace"]
    indexed = None
    if arm == "with":
        extra, indexed = add_trace(args.trace, base, project, env)
        command += extra
    started = time.time()
    try:
        # nosemgrep: python.lang.security.audit.dangerous-subprocess-use-tainted-env-args.dangerous-subprocess-use-tainted-env-args -- argument list without a shell, built from tasks.json and the local command line
        done = subprocess.run(command, input=f"{task['prompt']}\n\n{SPEC['suffix']}", cwd=project,
                              env=env, capture_output=True, text=True, timeout=args.timeout)
        out, code = done.stdout, done.returncode
    except subprocess.TimeoutExpired as expired:
        raw = expired.stdout or b""
        out, code = raw.decode("utf-8", "replace") if isinstance(raw, bytes) else raw, "timeout"
    (base / "stream.jsonl").write_text(out, "utf-8")
    events = [json.loads(line) for line in out.splitlines() if line.startswith("{")]
    result = next((e for e in events if e["type"] == "result"), {})
    messages = [e["message"] for e in events if e["type"] == "assistant"]
    usage = list(result.get("modelUsage", {}).values())
    # A killed run reports no usage. That is unknown, not zero.
    tokens = {key: sum(u.get(key, 0) for u in usage) if usage else None for key in TOKEN_KEYS}
    answer = result.get("result") or ""
    passed, detail = evaluate(task, project, answer)
    calls = [c["name"] for m in messages for c in m["content"] if c["type"] == "tool_use"]
    record = {
        "task": task["id"], "arm": arm, "model": model, "effort": args.effort, "run": number,
        "at": stamp, "traceVersion": args.version if arm == "with" else None, "exit": code,
        # A run the API refused says nothing about either arm: kept, but not averaged.
        "infraError": (result.get("api_error") or None) if result.get("is_error") else None,
        "passed": passed, "detail": scrub(detail, project),
        "totalTokens": sum(tokens.values()) if usage else None, **tokens,
        "costUsd": round(result["total_cost_usd"], 4) if usage else None, "steps": len({m["id"] for m in messages}),
        "tools": calls, "traceCalls": sum(c.startswith("mcp__trace") for c in calls), "indexedFiles": indexed,
        "seconds": round(time.time() - started, 1), "answer": scrub(answer, project),
        "diff": scrub(must(["git", "diff", "HEAD"], cwd=project)[:20000], project),
    }
    if not args.keep:
        shutil.rmtree(base, ignore_errors=True)
    return record


def leaked_instructions(folder):
    """Claude Code reads CLAUDE.md of every parent folder, so a work folder under the home
    directory puts the user's own ~/.claude/CLAUDE.md into both arms."""
    return [str(up / name) for up in (folder, *folder.parents)
            for name in ("CLAUDE.md", "CLAUDE.local.md", ".claude/CLAUDE.md") if (up / name).exists()]


def run(args):
    if leaked := leaked_instructions(WORK):
        sys.exit(f"{WORK} is below {', '.join(leaked)}, which both arms would read. "
                 "Set BENCH_WORK to a folder outside it (macOS: /Users/Shared/trace-existing-repo)")
    args.trace = args.trace.resolve()
    if not (args.trace / "dist/cli.js").exists():
        sys.exit(f"no build in {args.trace}: run `pnpm install && pnpm run build` there")
    commit = sh(["git", "rev-parse", "--short=12", "HEAD"], cwd=args.trace).stdout.strip()
    version = json.loads((args.trace / "package.json").read_text("utf-8"))["version"]
    args.version = f"{version}+{commit}" if commit else version
    stamp = datetime.datetime.now(datetime.timezone.utc).strftime("%Y%m%dT%H%M%SZ")
    chosen = [t for t in SPEC["tasks"] if not args.tasks or t["id"] in args.tasks or t["repo"] in args.tasks]
    args.out.parent.mkdir(parents=True, exist_ok=True)
    if args.out.exists():
        earlier = {json.loads(line)["traceVersion"] for line in args.out.read_text("utf-8").splitlines()}
        if earlier - {None, args.version}:
            sys.exit(f"{args.out} holds runs of another build {earlier - {None}}: use a new --out")
    # Arms alternate, so a slow or busy period hits both.
    for number in range(1, args.runs + 1):
        for task in chosen:
            for model in args.models:
                for arm in args.arms:
                    record = one_run(task, arm, model, args, number, stamp)
                    with args.out.open("a", encoding="utf-8") as file:
                        file.write(json.dumps(record, ensure_ascii=False) + "\n")
                    state = record["infraError"] or ("pass" if record["passed"] else "FAIL")
                    print(f"{task['id']:15} {model:18} {arm:8} #{number} {record['totalTokens'] or 0:>9,} tokens "
                          f"${record['costUsd'] or 0:.4f} {record['steps']:>2} steps "
                          f"{record['traceCalls']} trace calls {state}", flush=True)
                    if record["infraError"]:
                        sys.exit(f"stopped: the API refused the run ({record['infraError']})")


def report(args):
    records = [json.loads(line) for path in args.files for line in path.read_text("utf-8").splitlines()]
    refused = sum(bool(r["infraError"]) for r in records)
    unknown = sum(r["totalTokens"] is None and not r["infraError"] for r in records)
    records = [r for r in records if not r["infraError"] and r["totalTokens"] is not None]
    for model in sorted({r["model"] for r in records}):
        print(f"\n### {model}\n")
        print("| Task | Tokens without | Tokens with | Change | Cost change | Passed without | Passed with |")
        print("| --- | ---: | ---: | ---: | ---: | ---: | ---: |")
        totals = {"without": [0, 0], "with": [0, 0]}
        for task in SPEC["tasks"]:
            arms = {arm: [r for r in records if (r["task"], r["model"], r["arm"]) == (task["id"], model, arm)]
                    for arm in totals}
            if not all(arms.values()):
                continue
            mean = {arm: (statistics.mean(r["totalTokens"] for r in rows),
                          statistics.mean(r["costUsd"] for r in rows)) for arm, rows in arms.items()}
            for arm, pair in mean.items():
                totals[arm] = [a + b for a, b in zip(totals[arm], pair)]
            passed = {arm: f"{sum(r['passed'] for r in rows)}/{len(rows)}" for arm, rows in arms.items()}
            print(row(task["id"], mean, passed))
        print(row("**All tasks**", totals, {"without": "", "with": ""}))
    print(f"\n{len(records)} runs, failed runs included. {refused} refused by the API and "
          f"{unknown} killed by the timeout have no token count and are left out.")


def prefill(record):
    """All input the model read, cached or not."""
    return record["totalTokens"] - record["outputTokens"]


def saved(before, after):
    return f"{(1 - after / before) * 100:.1f}%"


def savings_rows(records, model, budget=None):
    """Pairs of the Nth run of both arms, in time order, and every record behind them.
    One-shot runs of another pack budget are another arm; the baseline is the same for all."""
    runs, seen = {}, {}
    for r in sorted(records, key=lambda r: (r["at"], r["run"])):
        if r["arm"] == "oneshot" and r.get("budget") != budget:
            continue
        if r["model"] == model and not r["infraError"] and r["totalTokens"] is not None:
            key = r["arm"], r["task"]
            seen[key] = seen.get(key, 0) + 1
            runs[(*key, seen[key])] = r
    pairs = [(runs["without", t, n], r) for (arm, t, n), r in runs.items()
             if arm == "oneshot" and ("without", t, n) in runs]
    return runs, pairs


def savings(args):
    records = [json.loads(line) for path in args.files for line in path.read_text("utf-8").splitlines()]
    kinds = {t["id"]: t["class"] for t in SPEC["tasks"]}
    groups = {(r["model"], r.get("budget")) for r in records if r["arm"] == "oneshot"}
    for model, budget in sorted(groups, key=lambda g: (g[0], g[1] or 0)):
        runs, pairs = savings_rows(records, model, budget)
        good = [(a, b) for a, b in pairs if a["passed"] and b["passed"]]
        print(f"\n### {model}, {f'pack budget {budget}' if budget else 'default pack budget'}\n")
        print("| Task | Prefill without | Prefill oneshot | Prefill saved | Output without | Output oneshot "
              "| Cost without | Cost oneshot | Passed without | Passed oneshot |")
        print("| --- | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: | ---: |")
        for task in kinds:
            both = [(a, b) for a, b in pairs if a["task"] == task]
            if not both:
                continue
            middle = [[statistics.median(f(p[i]) for p in both) for i in (0, 1)] for f in (
                prefill, lambda r: r["outputTokens"], lambda r: r["costUsd"])]
            passed = [f"{sum(p[i]['passed'] for p in both)}/{len(both)}" for i in (0, 1)]
            print(f"| {task} | {middle[0][0]:,.0f} | {middle[0][1]:,.0f} | {saved(*middle[0])} "
                  f"| {middle[1][0]:,.0f} | {middle[1][1]:,.0f} | ${middle[2][0]:.4f} | ${middle[2][1]:.4f} "
                  f"| {passed[0]} | {passed[1]} |")
        print("\n| Pairs | Count | Median prefill saved | Total prefill saved | Median cost saved | Total cost saved |")
        print("| --- | ---: | ---: | ---: | ---: | ---: |")
        edits = [(a, b) for a, b in good if kinds[a["task"]] != "question"]
        for name, chosen in (("Both passed, all tasks", good), ("Both passed, edits only", edits),
                             ("All pairs, failures included", pairs)):
            if chosen:
                cells = [text for f in (prefill, lambda r: r["costUsd"]) for text in (
                    f"{statistics.median((1 - f(b) / f(a)) * 100 for a, b in chosen):.1f}%",
                    saved(sum(f(a) for a, _ in chosen), sum(f(b) for _, b in chosen)))]
                print(f"| {name} | {len(chosen)} | {' | '.join(cells)} |")
        if pairs:
            # A failed one-shot still leaves the task to do: add the agent run that follows.
            cells = [saved(sum(f(a) for a, _ in pairs),
                           sum(f(b) + (0 if b["passed"] else f(a)) for a, b in pairs))
                     for f in (prefill, lambda r: r["costUsd"])]
            print(f"| All pairs, failed one-shots redone by the agent | {len(pairs)} | | {cells[0]} | | {cells[1]} |")
            routed = [(a, b) for a, b in pairs if b["route"].get("route") == "oneshot"]
            left = [saved(sum(f(a) for a, _ in pairs),
                          sum(f(a) for a, b in pairs if b["route"].get("route") != "oneshot")
                          + sum(f(b) + (0 if b["passed"] else f(a)) for a, b in routed))
                    for f in (prefill, lambda r: r["costUsd"])]
            print(f"| All pairs, one-shot only where `--auto` picks it ({len(routed)}), failures redone "
                  f"| {len(pairs)} | | {left[0]} | | {left[1]} |")
            best = max((1 - prefill(b) / prefill(a)) * 100 for a, b in pairs)
            over = sum(prefill(b) <= prefill(a) * 0.01 for a, b in good)
            print(f"\nPassed pairs that saved 99% or more prefill: {over}/{len(good)}. Best pair: {best:.1f}%.")
        for arm in ("without", "oneshot"):
            mine = [r for r in runs.values() if r["arm"] == arm]
            print(f"{arm}: {sum(r['passed'] for r in mine)}/{len(mine)} passed.")
    lost = [r for r in records if r["infraError"] or r["totalTokens"] is None]
    print(f"\n{len(lost)} runs without a token count (refused or timed out) are left out.")


def row(name, mean, passed):
    change = [f"{(b / a - 1) * 100:+.0f}%".replace("-", "−") if a else "n/a"
              for a, b in zip(mean["without"], mean["with"])]
    return (f"| {name} | {mean['without'][0]:,.0f} | {mean['with'][0]:,.0f} | {change[0]} | {change[1]} "
            f"| {passed['without']} | {passed['with']} |")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(required=True)
    commands.add_parser("self-test").set_defaults(do=self_test)
    go = commands.add_parser("run")
    go.add_argument("--trace", type=pathlib.Path, required=True)
    go.add_argument("--models", nargs="+", default=["claude-haiku-5-5"])
    go.add_argument("--effort", default="low")
    go.add_argument("--runs", type=int, default=3)
    go.add_argument("--tasks", nargs="*", help="task ids or repo names; default all")
    go.add_argument("--arms", nargs="+", choices=["without", "with", "oneshot"], default=["without", "with"])
    go.add_argument("--budget", type=int, help="pack token budget of the oneshot arm; default: the product's own")
    go.add_argument("--timeout", type=int, default=900)
    go.add_argument("--keep", action="store_true", help="keep each run's working copy")
    go.add_argument("--out", type=pathlib.Path, default=HERE / "results/local.jsonl")
    go.set_defaults(do=run)
    show = commands.add_parser("report")
    show.add_argument("files", nargs="+", type=pathlib.Path)
    show.set_defaults(do=report)
    save = commands.add_parser("savings")
    save.add_argument("files", nargs="+", type=pathlib.Path)
    save.set_defaults(do=savings)
    args = parser.parse_args()
    args.do(args)


if __name__ == "__main__":
    main()
