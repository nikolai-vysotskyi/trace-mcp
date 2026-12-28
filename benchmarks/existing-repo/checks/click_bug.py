"""unstyle() removes OSC 8 hyperlinks and still removes colour codes."""
import pathlib
import sys

sys.path.insert(0, str(pathlib.Path(sys.argv[1]) / "src"))
import click  # noqa: E402

ST, BEL = "\x1b\\", "\x07"
for end in (ST, BEL):
    link = f"\x1b]8;;https://example.com{end}link\x1b]8;;{end}"
    assert click.unstyle(link) == "link", (end, click.unstyle(link))
    two = f"a {link} b {link} c"
    assert click.unstyle(two) == "a link b link c", (end, click.unstyle(two))
    params = f"\x1b]8;id=1;https://example.com/?a=1;b=2{end}x\x1b]8;;{end}"
    assert click.unstyle(params) == "x", (end, click.unstyle(params))
assert click.unstyle(click.style("hi", fg="red", bold=True)) == "hi"
assert click.unstyle("plain [text]; 8;;") == "plain [text]; 8;;"
