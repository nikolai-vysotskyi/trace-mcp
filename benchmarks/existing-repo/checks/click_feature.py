"""IntRange(step=...) accepts only min + n * step; behaviour without it is unchanged."""
import pathlib
import sys

repo = pathlib.Path(sys.argv[1])
sys.path.insert(0, str(repo / "src"))
import click  # noqa: E402


def convert(kind, value):
    try:
        return kind.convert(value, None, None)
    except click.UsageError as error:
        return error.format_message()


by_five = click.IntRange(min=10, max=30, step=5)
assert [convert(by_five, v) for v in ("10", "15", "30")] == [10, 15, 30]
for bad in ("12", "29"):
    message = convert(by_five, bad)
    assert isinstance(message, str) and "step" in message.lower(), message
assert isinstance(convert(by_five, "35"), str)
even = click.IntRange(step=2)
assert convert(even, "-4") == -4 and convert(even, "0") == 0
assert isinstance(convert(even, "3"), str)
assert convert(click.IntRange(0, 10), "7") == 7
assert convert(click.IntRange(0, 10, clamp=True), "99") == 10
texts = [p.read_text("utf-8") for p in (repo / "tests").rglob("*.py")]
assert any("IntRange" in text and "step=" in text for text in texts), "no test for step"
