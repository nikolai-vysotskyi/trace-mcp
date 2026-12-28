"""Run a hidden Go test next to gin's own tests.

gin.py REPO HIDDEN_TEST [TEST_FILE NEEDLE]: the optional pair says which of the
repo's test files must mention the new feature.
"""
import pathlib
import subprocess
import sys

repo = pathlib.Path(sys.argv[1])
hidden = repo / "zz_hidden_check_test.go"
if len(sys.argv) > 3:
    assert sys.argv[4] in (repo / sys.argv[3]).read_text("utf-8"), "no test was added"
hidden.write_text((pathlib.Path(__file__).parent / sys.argv[2]).read_text("utf-8"), "utf-8")
try:
    run = subprocess.run(["go", "test", "-count=1", "."], cwd=repo, capture_output=True, text=True)
finally:
    hidden.unlink()
sys.stdout.write((run.stdout + run.stderr)[-2000:])
sys.exit(run.returncode)
