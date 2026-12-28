"""An interrupted prompt prints "Aborted." and no test expects the old text."""
import pathlib
import sys

repo = pathlib.Path(sys.argv[1])
sys.path.insert(0, str(repo / "src"))
import click  # noqa: E402
from click.testing import CliRunner  # noqa: E402


@click.command()
@click.option("--name", prompt=True)
def cli(name):
    click.echo(name)


result = CliRunner().invoke(cli, input="")
assert result.exit_code == 1, result.exit_code
assert "Aborted." in result.output, result.output
assert "Aborted!" not in result.output, result.output
stale = [str(p) for p in (repo / "tests").rglob("*.py") if '"Aborted!"' in p.read_text("utf-8")]
assert not stale, f"tests still expect the old text: {stale}"
