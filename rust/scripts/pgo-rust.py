#!/usr/bin/env python3
"""Profile-guided optimization (PGO) study harness for the Rust `trace` CLI.

Builds three variants of `trace-cli` from the same checkout and compares them
with an interleaved paired A/B run:

  baseline       `cargo build --release -p trace-cli`
  instrumented   baseline + `-Cprofile-generate=<raw dir>`, run over the study
                 workloads (cold index, forced reindex, MCP search and
                 `get_task_context` loops) to emit `.profraw` files
  profile-use    baseline + `-Cprofile-use=<merged profile>`

The profile-use binary is then compared against the baseline for cold index,
force index, MCP search, `get_task_context`, peak RSS, CPU time and binary
size. Nothing in the repository is modified and no PGO profile or setting is
committed: the harness writes only under `rust/target/pgo-study` (plus an
optional JSON report path).

Requirements:
  * macOS or Linux on the host target (uses wait4/getrusage for CPU + RSS).
  * `rustup component add llvm-tools-preview` (or LLVM_PROFDATA pointing at
    an `llvm-profdata` whose LLVM major matches `rustc -vV`'s LLVM version).

Usage (from the repository root):
    python3 rust/scripts/pgo-rust.py
    python3 rust/scripts/pgo-rust.py --rounds 7 --report /tmp/pgo-report.json
    python3 rust/scripts/pgo-rust.py --repro-check --report /tmp/pgo-report.json
    python3 rust/scripts/pgo-rust.py --self-test
    python3 rust/scripts/pgo-rust.py --help

The default workload corpus is 20 copies of `rust/fixtures/wp-l/shared-repo`,
matching the conformance perf gate's generated corpus. Pass `--corpus` to
point at an existing tree (for example a repository snapshot) instead.
"""

from __future__ import annotations

import argparse
import hashlib
import json
import math
import os
import platform
import queue
import re
import shutil
import signal
import statistics
import subprocess
import sys
import tempfile
import threading
import time
import unittest
from pathlib import Path

REPO_ROOT = Path(__file__).resolve().parents[2]
RUST_DIR = REPO_ROOT / "rust"
DEFAULT_FIXTURE = RUST_DIR / "fixtures" / "wp-l" / "shared-repo"
DEFAULT_WORKDIR = RUST_DIR / "target" / "pgo-study"
REPORT_SCHEMA = "trace-mcp.pgo-study.v1"

SEARCH_QUERIES = ["AuthService", "signToken", "normalizeEmail", "Button"]
TASK_QUERIES = [
    "Fix AuthService login token handling and session state",
    "Add email normalization to the user signup flow",
    "Update the Button component styles",
    "Refactor the User model persistence path",
]


def log(message: str) -> None:
    print(message, file=sys.stderr, flush=True)


def run_text(cmd: list[str], cwd: Path | None = None, env: dict[str, str] | None = None,
             timeout: float = 60.0) -> str:
    proc = subprocess.run(
        cmd,
        cwd=str(cwd) if cwd else None,
        env=env,
        capture_output=True,
        text=True,
        timeout=timeout,
    )
    if proc.returncode != 0:
        raise RuntimeError(
            f"command failed ({proc.returncode}): {' '.join(cmd)}\n"
            f"stdout: {proc.stdout[-800:]}\nstderr: {proc.stderr[-800:]}"
        )
    return proc.stdout


def find_cargo() -> str:
    candidates = [
        os.environ.get("CARGO"),
        shutil.which("cargo"),
        str(Path.home() / ".cargo" / "bin" / "cargo"),
    ]
    for candidate in candidates:
        if candidate and Path(candidate).is_file() and os.access(candidate, os.X_OK):
            return candidate
    raise SystemExit(
        "cargo not found. Put ~/.cargo/bin on PATH or set CARGO=/path/to/cargo."
    )


def parse_rustc_vv(cargo: str) -> dict[str, str]:
    rustc = Path(cargo).with_name("rustc")
    rustc_cmd = str(rustc) if rustc.is_file() else "rustc"
    out = run_text([rustc_cmd, "-vV"])
    info: dict[str, str] = {}
    for line in out.splitlines():
        if ": " in line:
            key, value = line.split(": ", 1)
            info[key.strip()] = value.strip()
    if "host" not in info or "LLVM version" not in info:
        raise SystemExit(f"could not parse rustc -vV output:\n{out}")
    return info


def llvm_major_from_version_text(text: str) -> str | None:
    match = re.search(r"LLVM version\s+(\d+)", text)
    if match:
        return match.group(1)
    match = re.search(r"version\s+(\d+)(?:\.\d+)*", text)
    if match:
        return match.group(1)
    # `rustc -vV` stores the bare value (`23.1.5`) under `LLVM version:`.
    match = re.match(r"\s*v?(\d+)(?:\.\d+)*", text)
    return match.group(1) if match else None


def find_llvm_profdata(cargo: str, rustc_info: dict[str, str]) -> tuple[str, str]:
    """Return (path, --version text), preferring the rustup llvm-tools match."""
    candidates: list[str] = []
    if os.environ.get("LLVM_PROFDATA"):
        candidates.append(os.environ["LLVM_PROFDATA"])
    try:
        sysroot = run_text([str(Path(cargo).with_name("rustc")), "--print", "sysroot"]).strip()
        host = rustc_info["host"]
        candidates.append(str(Path(sysroot) / "lib" / "rustlib" / host / "bin" / "llvm-profdata"))
    except Exception:
        pass
    which = shutil.which("llvm-profdata")
    if which:
        candidates.append(which)

    rustc_llvm = llvm_major_from_version_text(rustc_info["LLVM version"])
    mismatches: list[str] = []
    for candidate in candidates:
        path = Path(candidate)
        if not (path.is_file() and os.access(path, os.X_OK)):
            continue
        try:
            version_text = run_text([str(path), "--version"])
        except Exception as exc:  # pragma: no cover - environment dependent
            mismatches.append(f"{path}: {exc}")
            continue
        profdata_major = llvm_major_from_version_text(version_text)
        if rustc_llvm and profdata_major and profdata_major != rustc_llvm:
            mismatches.append(
                f"{path}: llvm-profdata LLVM {profdata_major} != rustc LLVM {rustc_llvm}"
            )
            continue
        return str(path), version_text.strip()
    detail = "\n".join(f"  - {item}" for item in mismatches)
    raise SystemExit(
        "no matching llvm-profdata found.\n"
        f"rustc uses LLVM {rustc_llvm}; install the component with "
        "`rustup component add llvm-tools-preview` or set LLVM_PROFDATA.\n"
        + (f"checked:\n{detail}" if detail else "")
    )


class LlvmVersionParsingTests(unittest.TestCase):
    def test_bare_rustc_vv_version(self) -> None:
        self.assertEqual(llvm_major_from_version_text("23.1.5"), "23")

    def test_bare_version_with_whitespace(self) -> None:
        self.assertEqual(llvm_major_from_version_text("  23.1.5\n"), "23")

    def test_rustup_prefixed_version(self) -> None:
        text = (
            "LLVM (http://llvm.org/):\n"
            "  LLVM version 23.1.5-rust-1.100.1-stable\n"
            "  Optimized build."
        )
        self.assertEqual(llvm_major_from_version_text(text), "23")

    def test_apple_prefixed_version(self) -> None:
        self.assertEqual(
            llvm_major_from_version_text("Apple LLVM version 21.0.0\n  Optimized build."),
            "21",
        )

    def test_lowercase_prefixed_version(self) -> None:
        self.assertEqual(llvm_major_from_version_text("version 22.0.1"), "22")

    def test_unknown_text_has_no_major(self) -> None:
        self.assertIsNone(llvm_major_from_version_text("not a version string"))


class ProfdataGuardTests(unittest.TestCase):
    def _make_tool(self, version_text: str) -> Path:
        directory = Path(tempfile.mkdtemp(prefix="pgo-profdata-test-"))
        self.addCleanup(shutil.rmtree, directory, True)
        tool = directory / "llvm-profdata"
        tool.write_text(f'#!/bin/sh\necho "{version_text}"\n', encoding="utf-8")
        tool.chmod(0o755)
        return tool

    def test_mismatched_major_is_refused_at_startup(self) -> None:
        tool = self._make_tool("Apple LLVM version 21.0.0")
        cargo = str(tool.parent / "missing-cargo")
        rustc_info = {"host": "aarch64-apple-darwin", "LLVM version": "23.1.5"}
        saved = os.environ.get("LLVM_PROFDATA")
        saved_path = os.environ.get("PATH", "")
        os.environ["LLVM_PROFDATA"] = str(tool)
        os.environ["PATH"] = str(tool.parent)
        try:
            with self.assertRaises(SystemExit) as caught:
                find_llvm_profdata(cargo, rustc_info)
        finally:
            if saved is None:
                os.environ.pop("LLVM_PROFDATA", None)
            else:
                os.environ["LLVM_PROFDATA"] = saved
            os.environ["PATH"] = saved_path
        message = str(caught.exception)
        self.assertIn("llvm-profdata LLVM 21 != rustc LLVM 23", message)
        self.assertIn("no matching llvm-profdata found", message)

    def test_matching_major_is_accepted(self) -> None:
        tool = self._make_tool("LLVM version 23.1.5-rust-1.100.1-stable")
        cargo = str(tool.parent / "missing-cargo")
        rustc_info = {"host": "aarch64-apple-darwin", "LLVM version": "23.1.5"}
        saved = os.environ.get("LLVM_PROFDATA")
        saved_path = os.environ.get("PATH", "")
        os.environ["LLVM_PROFDATA"] = str(tool)
        os.environ["PATH"] = str(tool.parent)
        try:
            path, version_text = find_llvm_profdata(cargo, rustc_info)
        finally:
            if saved is None:
                os.environ.pop("LLVM_PROFDATA", None)
            else:
                os.environ["LLVM_PROFDATA"] = saved
            os.environ["PATH"] = saved_path
        self.assertEqual(path, str(tool))
        self.assertIn("LLVM version 23.1.5", version_text)


def run_self_tests(test_names: list[str] | None = None) -> int:
    loader = unittest.defaultTestLoader
    if test_names:
        suite = unittest.TestSuite(loader.loadTestsFromName(name) for name in test_names)
    else:
        suite = loader.loadTestsFromTestCase(LlvmVersionParsingTests)
        suite.addTests(loader.loadTestsFromTestCase(ProfdataGuardTests))
    result = unittest.TextTestRunner(verbosity=2).run(suite)
    return 0 if result.wasSuccessful() else 1


def sha256_file(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1024 * 1024), b""):
            digest.update(chunk)
    return digest.hexdigest()


def file_size(path: Path) -> int:
    return path.stat().st_size


def remove_db(db: Path) -> None:
    for suffix in ("", "-wal", "-shm", "-journal"):
        Path(f"{db}{suffix}").unlink(missing_ok=True)


def base_env(home: Path) -> dict[str, str]:
    env = os.environ.copy()
    # A stray LLVM_PROFILE_FILE would redirect instrumented runtime output.
    env.pop("LLVM_PROFILE_FILE", None)
    env["TRACE_MCP_DATA_DIR"] = str(home)
    env["TRACE_MCP_HOME"] = str(home)
    env["TRACE_MCP_NO_DAEMON"] = "1"
    env["TRACE_MCP_NO_UPDATE_CHECK"] = "1"
    env["TRACE_MCP_AUTO_UPDATE"] = "0"
    env["NO_COLOR"] = "1"
    return env


def build_corpus(fixture: Path, dest: Path, copies: int) -> int:
    if not fixture.is_dir():
        raise SystemExit(f"fixture directory not found: {fixture}")
    if dest.exists():
        shutil.rmtree(dest)
    dest.mkdir(parents=True)
    (dest / "package.json").write_text(
        '{\n  "name": "trace-mcp-pgo-corpus",\n  "private": true\n}\n', encoding="utf-8"
    )
    entries = sorted(path for path in fixture.iterdir() if path.name != "package.json")
    for index in range(copies):
        for entry in entries:
            target = dest / f"copy_{index:03d}" / entry.name
            if entry.is_dir():
                shutil.copytree(entry, target)
            else:
                target.parent.mkdir(parents=True, exist_ok=True)
                shutil.copy2(entry, target)
    return count_files(dest)


def count_files(root: Path) -> int:
    return sum(1 for path in root.rglob("*") if path.is_file())


def wait4_timeout(pid: int, timeout: float):
    deadline = time.monotonic() + timeout
    while True:
        try:
            wpid, status, rusage = os.wait4(pid, os.WNOHANG)
        except ChildProcessError:
            raise RuntimeError(f"child {pid} already reaped")
        if wpid == pid:
            return wpid, status, rusage
        if time.monotonic() >= deadline:
            try:
                os.kill(pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                os.wait4(pid, 0)
            except ChildProcessError:
                pass
            raise TimeoutError(f"child {pid} timed out after {timeout:.1f}s")
        time.sleep(0.002)


def rusage_cpu_ms(rusage) -> float:
    return (rusage.ru_utime + rusage.ru_stime) * 1000.0


def rusage_max_rss_bytes(rusage) -> int:
    # macOS reports bytes, Linux reports KiB.
    raw = int(rusage.ru_maxrss)
    return raw * 1024 if sys.platform.startswith("linux") else raw


def tail_text(path: Path, limit: int = 800) -> str:
    try:
        data = path.read_text(encoding="utf-8", errors="replace")
    except OSError:
        return ""
    return data[-limit:]


def run_measured(
    cmd: list[str],
    *,
    env: dict[str, str],
    cwd: Path,
    timeout: float,
    out_path: Path,
    err_path: Path,
    label: str,
) -> dict:
    """Run cmd, returning wall/CPU/peak RSS from wait4 rusage."""
    out_path.parent.mkdir(parents=True, exist_ok=True)
    err_path.parent.mkdir(parents=True, exist_ok=True)
    with out_path.open("wb") as stdout, err_path.open("wb") as stderr:
        started = time.perf_counter()
        proc = subprocess.Popen(
            cmd,
            cwd=str(cwd),
            env=env,
            stdout=stdout,
            stderr=stderr,
        )
        try:
            _pid, status, rusage = wait4_timeout(proc.pid, timeout)
        except Exception:
            try:
                os.kill(proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            proc.returncode = -9
            raise
        wall_ms = (time.perf_counter() - started) * 1000.0
        proc.returncode = os.waitstatus_to_exitcode(status)
    if proc.returncode != 0:
        raise RuntimeError(
            f"{label} failed (exit {proc.returncode})\n"
            f"stdout: {tail_text(out_path)}\nstderr: {tail_text(err_path)}"
        )
    return {
        "wall_ms": wall_ms,
        "cpu_ms": rusage_cpu_ms(rusage),
        "peak_rss_bytes": rusage_max_rss_bytes(rusage),
        "exit_code": proc.returncode,
    }


def validate_index_report(path: Path, label: str, expect_nonzero: bool = True) -> dict:
    raw = path.read_text(encoding="utf-8", errors="replace").strip()
    try:
        report = json.loads(raw)
    except json.JSONDecodeError as exc:
        raise RuntimeError(f"{label}: invalid index JSON: {exc}\n{raw[-500:]}") from exc
    files_indexed = report.get("files_indexed")
    if not isinstance(files_indexed, int):
        raise RuntimeError(f"{label}: index report missing files_indexed: {raw[-500:]}")
    if expect_nonzero and files_indexed <= 0:
        raise RuntimeError(f"{label}: index report files_indexed={files_indexed}")
    return report


class McpSession:
    """Minimal newline-delimited JSON-RPC client for `trace serve --stdio`."""

    def __init__(
        self,
        binary: Path,
        *,
        root: Path,
        db: Path,
        home: Path,
        timeout: float,
        stderr_path: Path,
        label: str,
    ) -> None:
        self.label = label
        self.timeout = timeout
        self.stderr_path = stderr_path
        stderr_path.parent.mkdir(parents=True, exist_ok=True)
        self.stderr_handle = stderr_path.open("wb")
        self.proc = subprocess.Popen(
            [str(binary), "serve", "--stdio", "--root", str(root), "--db", str(db)],
            cwd=str(root),
            env=base_env(home),
            stdin=subprocess.PIPE,
            stdout=subprocess.PIPE,
            stderr=self.stderr_handle,
        )
        self.next_id = 1
        self.messages: queue.Queue[bytes | None] = queue.Queue()
        self.reader = threading.Thread(target=self._read_loop, daemon=True)
        self.reader.start()
        self.closed = False

    def _read_loop(self) -> None:
        try:
            for raw in iter(self.proc.stdout.readline, b""):
                self.messages.put(raw)
        finally:
            self.messages.put(None)

    def _send(self, message: dict) -> None:
        if self.proc.stdin is None:
            raise RuntimeError(f"{self.label}: stdin closed")
        payload = json.dumps(message, separators=(",", ":")).encode("utf-8") + b"\n"
        self.proc.stdin.write(payload)
        self.proc.stdin.flush()

    def notify(self, method: str, params: dict | None = None) -> None:
        message: dict = {"jsonrpc": "2.0", "method": method}
        if params is not None:
            message["params"] = params
        self._send(message)

    def request(self, method: str, params: dict | None = None) -> tuple[dict, float]:
        request_id = self.next_id
        self.next_id += 1
        message: dict = {"jsonrpc": "2.0", "id": request_id, "method": method}
        if params is not None:
            message["params"] = params
        started = time.perf_counter()
        self._send(message)
        deadline = started + self.timeout
        while True:
            remaining = deadline - time.perf_counter()
            if remaining <= 0:
                raise TimeoutError(
                    f"{self.label}: timed out waiting for response to {method} "
                    f"(stderr: {tail_text(self.stderr_path)})"
                )
            try:
                raw = self.messages.get(timeout=remaining)
            except queue.Empty:
                raise TimeoutError(
                    f"{self.label}: timed out waiting for response to {method}"
                ) from None
            if raw is None:
                raise RuntimeError(
                    f"{self.label}: server exited before responding to {method} "
                    f"(stderr: {tail_text(self.stderr_path)})"
                )
            line = raw.decode("utf-8", errors="replace").strip()
            if not line:
                continue
            try:
                value = json.loads(line)
            except json.JSONDecodeError as exc:
                raise RuntimeError(f"{self.label}: invalid JSON from server: {line[:400]}") from exc
            if value.get("id") == request_id:
                return value, (time.perf_counter() - started) * 1000.0
            # Server notifications are not responses; ignore them.

    def initialize(self) -> float:
        response, elapsed = self.request(
            "initialize",
            {
                "protocolVersion": "2024-11-05",
                "capabilities": {},
                "clientInfo": {"name": "trace-mcp-pgo-study", "version": "1.0"},
            },
        )
        if "result" not in response:
            raise RuntimeError(f"{self.label}: initialize failed: {response}")
        self.notify("notifications/initialized", {})
        tools_response, _ = self.request("tools/list", {})
        if "result" not in tools_response:
            raise RuntimeError(f"{self.label}: tools/list failed: {tools_response}")
        return elapsed

    def call_tool(self, name: str, arguments: dict) -> float:
        response, elapsed = self.request(
            "tools/call", {"name": name, "arguments": arguments}
        )
        if "result" not in response:
            raise RuntimeError(f"{self.label}: {name} returned no result: {response}")
        if response["result"].get("isError") is True:
            raise RuntimeError(f"{self.label}: {name} returned isError=true: {response}")
        return elapsed

    def close(self) -> dict:
        if self.closed:
            raise RuntimeError(f"{self.label}: already closed")
        self.closed = True
        try:
            if self.proc.stdin is not None:
                self.proc.stdin.close()
        except OSError:
            pass
        try:
            _pid, status, rusage = wait4_timeout(self.proc.pid, 30.0)
        except Exception:
            try:
                os.kill(self.proc.pid, signal.SIGKILL)
            except ProcessLookupError:
                pass
            try:
                os.wait4(self.proc.pid, 0)
            except ChildProcessError:
                pass
            self.stderr_handle.close()
            raise
        self.proc.returncode = os.waitstatus_to_exitcode(status)
        self.reader.join(timeout=2.0)
        try:
            self.proc.stdout.close()
        except OSError:
            pass
        self.stderr_handle.close()
        if self.proc.returncode != 0:
            raise RuntimeError(
                f"{self.label}: server exited with {self.proc.returncode}\n"
                f"stderr: {tail_text(self.stderr_path)}"
            )
        return {
            "exit_code": self.proc.returncode,
            "cpu_ms": rusage_cpu_ms(rusage),
            "peak_rss_bytes": rusage_max_rss_bytes(rusage),
        }

    def abort(self) -> None:
        if self.closed:
            return
        self.closed = True
        try:
            if self.proc.stdin is not None:
                self.proc.stdin.close()
        except OSError:
            pass
        try:
            os.kill(self.proc.pid, signal.SIGKILL)
        except ProcessLookupError:
            pass
        try:
            os.wait4(self.proc.pid, 0)
        except ChildProcessError:
            pass
        try:
            self.stderr_handle.close()
        except OSError:
            pass


def percentile(values: list[float], fraction: float) -> float:
    if not values:
        raise ValueError("percentile of empty list")
    ordered = sorted(values)
    position = (len(ordered) - 1) * fraction
    low = math.floor(position)
    high = math.ceil(position)
    if low == high:
        return ordered[low]
    return ordered[low] * (high - position) + ordered[high] * (position - low)


def run_mcp_scenario(
    binary: Path,
    *,
    root: Path,
    db: Path,
    home: Path,
    workdir: Path,
    label: str,
    tool: str,
    calls: int,
    warmups: int,
    timeout: float,
) -> dict:
    queries = SEARCH_QUERIES if tool == "search" else TASK_QUERIES
    session = McpSession(
        binary,
        root=root,
        db=db,
        home=home,
        timeout=timeout,
        stderr_path=workdir / "logs" / f"{label}.stderr",
        label=label,
    )
    try:
        init_ms = session.initialize()
        for index in range(warmups):
            query = queries[index % len(queries)]
            session.call_tool(tool, tool_arguments(tool, query))
        samples: list[float] = []
        loop_started = time.perf_counter()
        for index in range(calls):
            query = queries[index % len(queries)]
            samples.append(session.call_tool(tool, tool_arguments(tool, query)))
        loop_wall_ms = (time.perf_counter() - loop_started) * 1000.0
        server = session.close()
    except Exception:
        session.abort()
        raise
    return {
        "wall_ms": loop_wall_ms,
        "cpu_ms": server["cpu_ms"],
        "peak_rss_bytes": server["peak_rss_bytes"],
        "init_ms": init_ms,
        "latency_samples_ms": samples,
        "latency_p50_ms": percentile(samples, 0.50),
        "latency_p95_ms": percentile(samples, 0.95),
    }


def tool_arguments(tool: str, query: str) -> dict:
    if tool == "search":
        return {"query": query, "limit": 10}
    if tool == "get_task_context":
        return {"task": query, "focus": "broad"}
    raise ValueError(f"unsupported tool {tool}")


def build_variant(
    cargo: str,
    *,
    target_dir: Path,
    rustflags: str,
    log_path: Path,
    label: str,
) -> tuple[Path, float]:
    env = os.environ.copy()
    env.pop("CARGO_ENCODED_RUSTFLAGS", None)
    if rustflags:
        env["RUSTFLAGS"] = rustflags
    else:
        env.pop("RUSTFLAGS", None)
    env["CARGO_TARGET_DIR"] = str(target_dir)
    env["PATH"] = str(Path(cargo).parent) + os.pathsep + env.get("PATH", "")
    log_path.parent.mkdir(parents=True, exist_ok=True)
    started = time.perf_counter()
    log(f"[build] {label}: {Path(cargo).name} build --release -p trace-cli (target {target_dir})")
    with log_path.open("w", encoding="utf-8") as log_handle:
        proc = subprocess.run(
            [cargo, "build", "--release", "--locked", "-p", "trace-cli"],
            cwd=str(RUST_DIR),
            env=env,
            stdout=log_handle,
            stderr=subprocess.STDOUT,
        )
    elapsed = time.perf_counter() - started
    if proc.returncode != 0:
        raise SystemExit(
            f"{label} build failed (exit {proc.returncode}); see {log_path}\n"
            + tail_text(log_path, 2000)
        )
    binary = target_dir / "release" / "trace"
    if not binary.is_file():
        raise SystemExit(f"{label} build produced no binary at {binary}")
    log(f"[build] {label}: {binary} ({file_size(binary):,} bytes, {elapsed:.1f}s)")
    return binary, elapsed


def train_profile(
    instrumented: Path,
    *,
    corpus: Path,
    workdir: Path,
    rounds: int,
    search_calls: int,
    task_calls: int,
    warmups: int,
    timeout: float,
) -> None:
    """Run the instrumented binary over the study workloads."""
    raw_dir = workdir / "profraw"
    log(f"[train] running {rounds} instrumented round(s); raw profiles -> {raw_dir}")
    for round_index in range(rounds):
        home = workdir / "homes" / f"train-{round_index}"
        home.mkdir(parents=True, exist_ok=True)
        db = workdir / "dbs" / f"train-{round_index}.db"
        db.parent.mkdir(parents=True, exist_ok=True)
        remove_db(db)
        cold_out = workdir / "logs" / f"train-{round_index}-cold.json"
        cold = run_measured(
            [str(instrumented), "index", str(corpus), "--db", str(db), "--json"],
            env=base_env(home),
            cwd=corpus,
            timeout=timeout,
            out_path=cold_out,
            err_path=workdir / "logs" / f"train-{round_index}-cold.stderr",
            label=f"train cold {round_index}",
        )
        validate_index_report(cold_out, f"train cold {round_index}")
        force_out = workdir / "logs" / f"train-{round_index}-force.json"
        run_measured(
            [str(instrumented), "index", str(corpus), "--db", str(db), "--json", "--force"],
            env=base_env(home),
            cwd=corpus,
            timeout=timeout,
            out_path=force_out,
            err_path=workdir / "logs" / f"train-{round_index}-force.stderr",
            label=f"train force {round_index}",
        )
        validate_index_report(force_out, f"train force {round_index}")
        run_mcp_scenario(
            instrumented,
            root=corpus,
            db=db,
            home=home,
            workdir=workdir,
            label=f"train-{round_index}-search",
            tool="search",
            calls=search_calls,
            warmups=warmups,
            timeout=timeout,
        )
        run_mcp_scenario(
            instrumented,
            root=corpus,
            db=db,
            home=home,
            workdir=workdir,
            label=f"train-{round_index}-task",
            tool="get_task_context",
            calls=task_calls,
            warmups=warmups,
            timeout=timeout,
        )
        log(
            f"[train] round {round_index}: cold {cold['wall_ms']:.1f} ms, "
            f"force done, search/task done"
        )


def merge_profiles(profdata: str, raw_dir: Path, merged_path: Path, log_path: Path) -> dict:
    raw_files = sorted(raw_dir.glob("*.profraw"))
    if not raw_files:
        raise SystemExit(
            f"no .profraw files produced in {raw_dir}; was the instrumented binary run?"
        )
    raw_bytes = sum(file_size(path) for path in raw_files)
    merged_path.parent.mkdir(parents=True, exist_ok=True)
    log(f"[merge] merging {len(raw_files)} raw profile(s) ({raw_bytes:,} bytes) -> {merged_path}")
    log_path.parent.mkdir(parents=True, exist_ok=True)
    cmd = [profdata, "merge", "-o", str(merged_path), *[str(path) for path in raw_files]]
    with log_path.open("w", encoding="utf-8") as log_handle:
        proc = subprocess.run(cmd, stdout=log_handle, stderr=subprocess.STDOUT)
    if proc.returncode != 0:
        raise SystemExit(
            f"llvm-profdata merge failed (exit {proc.returncode}); see {log_path}\n"
            + tail_text(log_path, 2000)
        )
    if not merged_path.is_file() or file_size(merged_path) == 0:
        raise SystemExit(f"merged profile is empty: {merged_path}")
    merged_sha = sha256_file(merged_path)
    # Cargo fingerprints the RUSTFLAGS string, not the file it points at: put
    # the digest in the filename so a changed profile forces a fresh build.
    final_path = merged_path.with_name(f"merged-{merged_sha[:12]}.profdata")
    if final_path != merged_path:
        merged_path.replace(final_path)
    log(f"[merge] wrote {final_path} ({file_size(final_path):,} bytes)")
    return {
        "raw_files": len(raw_files),
        "raw_bytes": raw_bytes,
        "merged_path": str(final_path),
        "merged_bytes": file_size(final_path),
        "merged_sha256": merged_sha,
    }


def count_profile_warnings(log_path: Path) -> dict:
    text = tail_text(log_path, limit=10_000_000)
    lines = text.splitlines()
    missing = [line for line in lines if "missing" in line.lower() and "profile" in line.lower()]
    stale = [line for line in lines if "out of date" in line.lower()]
    return {"missing_function_warning_lines": len(missing), "out_of_date_warning_lines": len(stale)}


def measure_cold_force(
    binary: Path,
    *,
    corpus: Path,
    workdir: Path,
    label: str,
    timeout: float,
) -> tuple[dict, dict, Path, Path]:
    home = workdir / "homes" / label
    home.mkdir(parents=True, exist_ok=True)
    db = workdir / "dbs" / f"{label}.db"
    db.parent.mkdir(parents=True, exist_ok=True)
    remove_db(db)
    cold_out = workdir / "logs" / f"{label}-cold.json"
    cold = run_measured(
        [str(binary), "index", str(corpus), "--db", str(db), "--json"],
        env=base_env(home),
        cwd=corpus,
        timeout=timeout,
        out_path=cold_out,
        err_path=workdir / "logs" / f"{label}-cold.stderr",
        label=f"{label} cold index",
    )
    validate_index_report(cold_out, f"{label} cold index")
    force_out = workdir / "logs" / f"{label}-force.json"
    force = run_measured(
        [str(binary), "index", str(corpus), "--db", str(db), "--json", "--force"],
        env=base_env(home),
        cwd=corpus,
        timeout=timeout,
        out_path=force_out,
        err_path=workdir / "logs" / f"{label}-force.stderr",
        label=f"{label} force index",
    )
    validate_index_report(force_out, f"{label} force index")
    return cold, force, db, home


def measure_round(
    binary: Path,
    *,
    variant: str,
    round_index: int,
    corpus: Path,
    workdir: Path,
    search_calls: int,
    task_calls: int,
    warmups: int,
    timeout: float,
) -> dict:
    label = f"{variant}-r{round_index}"
    cold, force, db, home = measure_cold_force(
        binary, corpus=corpus, workdir=workdir, label=label, timeout=timeout
    )
    search = run_mcp_scenario(
        binary,
        root=corpus,
        db=db,
        home=home,
        workdir=workdir,
        label=f"{label}-search",
        tool="search",
        calls=search_calls,
        warmups=warmups,
        timeout=timeout,
    )
    task = run_mcp_scenario(
        binary,
        root=corpus,
        db=db,
        home=home,
        workdir=workdir,
        label=f"{label}-task",
        tool="get_task_context",
        calls=task_calls,
        warmups=warmups,
        timeout=timeout,
    )
    return {
        "round": round_index,
        "variant": variant,
        "cold_index": {k: cold[k] for k in ("wall_ms", "cpu_ms", "peak_rss_bytes")},
        "force_index": {k: force[k] for k in ("wall_ms", "cpu_ms", "peak_rss_bytes")},
        "search": search,
        "task_context": task,
    }


def summarize_variant(rounds: list[dict]) -> dict:
    def median_of(section: str, field: str) -> float:
        return statistics.median(round_[section][field] for round_ in rounds)

    search_latencies = [
        sample for round_ in rounds for sample in round_["search"]["latency_samples_ms"]
    ]
    task_latencies = [
        sample for round_ in rounds for sample in round_["task_context"]["latency_samples_ms"]
    ]
    return {
        "cold_index": {
            "wall_ms": median_of("cold_index", "wall_ms"),
            "cpu_ms": median_of("cold_index", "cpu_ms"),
            "peak_rss_bytes": statistics.median(
                round_["cold_index"]["peak_rss_bytes"] for round_ in rounds
            ),
        },
        "force_index": {
            "wall_ms": median_of("force_index", "wall_ms"),
            "cpu_ms": median_of("force_index", "cpu_ms"),
            "peak_rss_bytes": statistics.median(
                round_["force_index"]["peak_rss_bytes"] for round_ in rounds
            ),
        },
        "search": {
            "wall_ms": median_of("search", "wall_ms"),
            "cpu_ms": median_of("search", "cpu_ms"),
            "peak_rss_bytes": statistics.median(
                round_["search"]["peak_rss_bytes"] for round_ in rounds
            ),
            "init_ms": median_of("search", "init_ms"),
            "call_p50_ms": percentile(search_latencies, 0.50),
            "call_p95_ms": percentile(search_latencies, 0.95),
            "call_samples": len(search_latencies),
        },
        "task_context": {
            "wall_ms": median_of("task_context", "wall_ms"),
            "cpu_ms": median_of("task_context", "cpu_ms"),
            "peak_rss_bytes": statistics.median(
                round_["task_context"]["peak_rss_bytes"] for round_ in rounds
            ),
            "init_ms": median_of("task_context", "init_ms"),
            "call_p50_ms": percentile(task_latencies, 0.50),
            "call_p95_ms": percentile(task_latencies, 0.95),
            "call_samples": len(task_latencies),
        },
    }


def delta_summary(baseline: dict, pgo: dict) -> dict:
    deltas: dict = {}
    for scenario, fields in baseline.items():
        deltas[scenario] = {}
        for field, base_value in fields.items():
            if not isinstance(base_value, (int, float)) or isinstance(base_value, bool):
                continue
            pgo_value = pgo[scenario][field]
            delta_abs = pgo_value - base_value
            delta_pct = (delta_abs / base_value * 100.0) if base_value else 0.0
            deltas[scenario][field] = {
                "baseline": base_value,
                "pgo": pgo_value,
                "delta_abs": delta_abs,
                "delta_pct": delta_pct,
            }
    return deltas


def print_summary(report: dict) -> None:
    summary = report["measurements"]["summary"]
    base = summary["baseline"]
    pgo = summary["pgo"]
    rows = [
        ("binary size", "bytes", report["binaries"]["baseline"]["size_bytes"],
         report["binaries"]["pgo"]["size_bytes"]),
        ("cold index wall", "ms", base["cold_index"]["wall_ms"], pgo["cold_index"]["wall_ms"]),
        ("cold index CPU", "ms", base["cold_index"]["cpu_ms"], pgo["cold_index"]["cpu_ms"]),
        ("cold index peak RSS", "MB", base["cold_index"]["peak_rss_bytes"] / 1e6,
         pgo["cold_index"]["peak_rss_bytes"] / 1e6),
        ("force index wall", "ms", base["force_index"]["wall_ms"], pgo["force_index"]["wall_ms"]),
        ("force index CPU", "ms", base["force_index"]["cpu_ms"], pgo["force_index"]["cpu_ms"]),
        ("force index peak RSS", "MB", base["force_index"]["peak_rss_bytes"] / 1e6,
         pgo["force_index"]["peak_rss_bytes"] / 1e6),
        ("MCP search loop wall", "ms", base["search"]["wall_ms"], pgo["search"]["wall_ms"]),
        ("MCP search server CPU", "ms", base["search"]["cpu_ms"], pgo["search"]["cpu_ms"]),
        ("MCP search server RSS", "MB", base["search"]["peak_rss_bytes"] / 1e6,
         pgo["search"]["peak_rss_bytes"] / 1e6),
        ("MCP search p50", "ms", base["search"]["call_p50_ms"], pgo["search"]["call_p50_ms"]),
        ("MCP search p95", "ms", base["search"]["call_p95_ms"], pgo["search"]["call_p95_ms"]),
        ("MCP task loop wall", "ms", base["task_context"]["wall_ms"],
         pgo["task_context"]["wall_ms"]),
        ("MCP task server CPU", "ms", base["task_context"]["cpu_ms"],
         pgo["task_context"]["cpu_ms"]),
        ("MCP task server RSS", "MB", base["task_context"]["peak_rss_bytes"] / 1e6,
         pgo["task_context"]["peak_rss_bytes"] / 1e6),
        ("MCP task p50", "ms", base["task_context"]["call_p50_ms"],
         pgo["task_context"]["call_p50_ms"]),
        ("MCP task p95", "ms", base["task_context"]["call_p95_ms"],
         pgo["task_context"]["call_p95_ms"]),
    ]
    print(f"{'metric':<30} {'unit':<5} {'baseline':>14} {'pgo':>14} {'delta':>12}")
    for label, unit, baseline_value, pgo_value in rows:
        delta_pct = (
            (pgo_value - baseline_value) / baseline_value * 100.0 if baseline_value else 0.0
        )
        print(
            f"{label:<30} {unit:<5} {baseline_value:>14,.2f} {pgo_value:>14,.2f} "
            f"{delta_pct:>+11.2f}%"
        )


def main() -> int:
    parser = argparse.ArgumentParser(
        description="PGO study harness for the Rust trace CLI (build, train, measure)."
    )
    parser.add_argument("--fixture", type=Path, default=DEFAULT_FIXTURE,
                        help=f"fixture tree to copy (default: {DEFAULT_FIXTURE})")
    parser.add_argument("--corpus", type=Path, default=None,
                        help="use an existing corpus instead of copying the fixture")
    parser.add_argument("--copies", type=int, default=20,
                        help="fixture copies in the generated corpus (default: 20)")
    parser.add_argument("--rounds", type=int, default=5,
                        help="paired A/B measurement rounds (default: 5)")
    parser.add_argument("--search-calls", type=int, default=100,
                        help="MCP search calls per round (default: 100)")
    parser.add_argument("--task-calls", type=int, default=25,
                        help="MCP get_task_context calls per round (default: 25)")
    parser.add_argument("--warmups", type=int, default=2,
                        help="warm-up calls per MCP scenario (default: 2)")
    parser.add_argument("--train-rounds", type=int, default=2,
                        help="instrumented training rounds (default: 2)")
    parser.add_argument("--train-search-calls", type=int, default=50,
                        help="instrumented MCP search calls per training round (default: 50)")
    parser.add_argument("--train-task-calls", type=int, default=10,
                        help="instrumented MCP get_task_context calls per training round (default: 10)")
    parser.add_argument("--timeout", type=float, default=180.0,
                        help="per-command timeout in seconds (default: 180)")
    parser.add_argument("--workdir", type=Path, default=DEFAULT_WORKDIR,
                        help=f"artifact/work directory (default: {DEFAULT_WORKDIR})")
    parser.add_argument("--report", type=Path, default=None,
                        help="write the full JSON report to this path")
    parser.add_argument("--clean", action="store_true",
                        help="remove the work directory before starting")
    parser.add_argument("--repro-check", action="store_true",
                        help="rebuild the profile-use variant in a second target dir and compare")
    parser.add_argument("--self-test", action="store_true",
                        help="run the harness unit tests (LLVM version parsing and profdata guard)")
    args = parser.parse_args()

    if args.self_test:
        return run_self_tests()
    if args.rounds < 1:
        parser.error("--rounds must be >= 1")
    if args.copies < 1 and args.corpus is None:
        parser.error("--copies must be >= 1")
    if not hasattr(os, "wait4"):
        raise SystemExit("this harness requires POSIX wait4/getrusage (macOS or Linux)")

    workdir = args.workdir.resolve()
    if args.clean and workdir.exists():
        log(f"[clean] removing {workdir}")
        shutil.rmtree(workdir)
    workdir.mkdir(parents=True, exist_ok=True)
    (workdir / "logs").mkdir(parents=True, exist_ok=True)

    cargo = find_cargo()
    rustc_info = parse_rustc_vv(cargo)
    profdata, profdata_version = find_llvm_profdata(cargo, rustc_info)
    cargo_version = run_text([cargo, "--version"]).strip()
    log(f"[env] cargo: {cargo_version}")
    log(f"[env] rustc: {rustc_info.get('release')} host={rustc_info.get('host')} "
        f"LLVM={rustc_info.get('LLVM version')}")
    log(f"[env] llvm-profdata: {profdata}")

    # Corpus.
    if args.corpus is not None:
        corpus = args.corpus.resolve()
        if not corpus.is_dir():
            raise SystemExit(f"corpus directory not found: {corpus}")
        corpus_files = count_files(corpus)
        corpus_source = {"kind": "existing", "path": str(corpus)}
    else:
        corpus = workdir / "corpus"
        fixture = args.fixture.resolve()
        log(f"[corpus] building {args.copies} copies of {fixture} -> {corpus}")
        corpus_files = build_corpus(fixture, corpus, args.copies)
        corpus_source = {
            "kind": "fixture",
            "fixture": str(fixture),
            "copies": args.copies,
            "path": str(corpus),
        }
    log(f"[corpus] {corpus_files} files at {corpus}")

    base_rustflags = os.environ.get("RUSTFLAGS", "").strip()

    def flags(*extra: str) -> str:
        return " ".join(part for part in (base_rustflags, *extra) if part)

    # Baseline build.
    baseline_target = workdir / "target-baseline"
    baseline, baseline_build_s = build_variant(
        cargo,
        target_dir=baseline_target,
        rustflags=flags(),
        log_path=workdir / "logs" / "build-baseline.log",
        label="baseline",
    )

    # Instrumented build + training + merge.
    raw_dir = workdir / "profraw"
    if raw_dir.exists():
        shutil.rmtree(raw_dir)
    raw_dir.mkdir(parents=True, exist_ok=True)
    instrumented_target = workdir / "target-instrumented"
    instrumented, instrumented_build_s = build_variant(
        cargo,
        target_dir=instrumented_target,
        rustflags=flags(f"-Cprofile-generate={raw_dir}"),
        log_path=workdir / "logs" / "build-instrumented.log",
        label="instrumented",
    )
    train_profile(
        instrumented,
        corpus=corpus,
        workdir=workdir,
        rounds=args.train_rounds,
        search_calls=args.train_search_calls,
        task_calls=args.train_task_calls,
        warmups=args.warmups,
        timeout=args.timeout,
    )
    profile_info = merge_profiles(
        profdata, raw_dir, raw_dir / "merged.profdata", workdir / "logs" / "merge-profile.log"
    )
    merged_profile = Path(profile_info["merged_path"])

    # Profile-use build.
    profile_use_target = workdir / "target-profile-use"
    pgo, profile_use_build_s = build_variant(
        cargo,
        target_dir=profile_use_target,
        rustflags=flags(f"-Cprofile-use={merged_profile}"),
        log_path=workdir / "logs" / "build-profile-use.log",
        label="profile-use",
    )
    profile_warnings = count_profile_warnings(workdir / "logs" / "build-profile-use.log")
    log(
        "[profile] profile-use build warnings: "
        + json.dumps(profile_warnings)
    )

    repro_info: dict | None = None
    if args.repro_check:
        repro_target = workdir / "target-profile-use-repro"
        repro_binary, repro_build_s = build_variant(
            cargo,
            target_dir=repro_target,
            rustflags=flags(f"-Cprofile-use={merged_profile}"),
            log_path=workdir / "logs" / "build-profile-use-repro.log",
            label="profile-use-repro",
        )
        repro_info = {
            "rebuild_seconds": repro_build_s,
            "size_bytes": file_size(repro_binary),
            "sha256": sha256_file(repro_binary),
            "identical_to_primary": (
                repro_binary.read_bytes() == pgo.read_bytes()
            ),
        }
        log(f"[repro] second profile-use build identical: {repro_info['identical_to_primary']}")

    # Verify binaries report a version before measuring.
    for label, binary in (("baseline", baseline), ("pgo", pgo)):
        version = run_text([str(binary), "--version"]).strip()
        log(f"[binary] {label} {binary} ({file_size(binary):,} bytes) -> {version}")

    binaries_report = {
        "baseline": {
            "path": str(baseline),
            "size_bytes": file_size(baseline),
            "sha256": sha256_file(baseline),
            "build_seconds": baseline_build_s,
        },
        "pgo": {
            "path": str(pgo),
            "size_bytes": file_size(pgo),
            "sha256": sha256_file(pgo),
            "build_seconds": profile_use_build_s,
        },
        "size_delta_bytes": file_size(pgo) - file_size(baseline),
        "size_delta_pct": (file_size(pgo) - file_size(baseline)) / file_size(baseline) * 100.0,
    }

    # Paired interleaved A/B measurement.
    log(
        f"[measure] {args.rounds} round(s): {args.search_calls} search + "
        f"{args.task_calls} get_task_context calls per variant per round"
    )
    rounds: list[dict] = []
    for round_index in range(args.rounds):
        # Alternate which binary goes first to spread machine drift.
        order = (
            [("baseline", baseline), ("pgo", pgo)]
            if round_index % 2 == 0
            else [("pgo", pgo), ("baseline", baseline)]
        )
        entry: dict = {"round": round_index, "order": [name for name, _ in order]}
        for name, binary in order:
            log(f"[measure] round {round_index}: {name}")
            entry[name] = measure_round(
                binary,
                variant=name,
                round_index=round_index,
                corpus=corpus,
                workdir=workdir,
                search_calls=args.search_calls,
                task_calls=args.task_calls,
                warmups=args.warmups,
                timeout=args.timeout,
            )
        rounds.append(entry)

    baseline_rounds = [round_["baseline"] for round_ in rounds]
    pgo_rounds = [round_["pgo"] for round_ in rounds]
    summary = {
        "baseline": summarize_variant(baseline_rounds),
        "pgo": summarize_variant(pgo_rounds),
    }
    summary["delta"] = delta_summary(summary["baseline"], summary["pgo"])

    report = {
        "schema": REPORT_SCHEMA,
        "generated_at": time.strftime("%Y-%m-%dT%H:%M:%SZ", time.gmtime()),
        "host": {
            "platform": platform.platform(),
            "machine": platform.machine(),
            "processor": platform.processor(),
            "python": platform.python_version(),
            "cpu_count": os.cpu_count(),
        },
        "toolchain": {
            "cargo": cargo_version,
            "rustc": rustc_info.get("release"),
            "host": rustc_info.get("host"),
            "llvm_version": rustc_info.get("LLVM version"),
            "llvm_profdata": profdata,
            "llvm_profdata_version": profdata_version,
            "base_rustflags": base_rustflags,
        },
        "corpus": {**corpus_source, "files": corpus_files},
        "config": {
            "rounds": args.rounds,
            "search_calls": args.search_calls,
            "task_calls": args.task_calls,
            "warmups": args.warmups,
            "train_rounds": args.train_rounds,
            "train_search_calls": args.train_search_calls,
            "train_task_calls": args.train_task_calls,
            "search_queries": SEARCH_QUERIES,
            "task_queries": TASK_QUERIES,
            "workdir": str(workdir),
        },
        "profile": {**profile_info, **profile_warnings},
        "builds": {
            "baseline_log": str(workdir / "logs" / "build-baseline.log"),
            "instrumented_log": str(workdir / "logs" / "build-instrumented.log"),
            "profile_use_log": str(workdir / "logs" / "build-profile-use.log"),
            "instrumented_build_seconds": instrumented_build_s,
        },
        "binaries": binaries_report,
        "reproducibility": repro_info,
        "measurements": {"rounds": rounds, "summary": summary},
    }

    print()
    print_summary(report)
    print()
    if args.report is not None:
        args.report.parent.mkdir(parents=True, exist_ok=True)
        args.report.write_text(json.dumps(report, indent=2) + "\n", encoding="utf-8")
        log(f"[report] wrote {args.report}")

    return 0


if __name__ == "__main__":
    raise SystemExit(main())
