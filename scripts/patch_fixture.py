"""Build tiny, real unified patches for the shared tree tests."""

from pathlib import Path


def add_patch(root: Path, path: str, before: str, after: str) -> None:
    directory = root / "tangent-chromium/patches"
    (directory / "manifest.json").write_text('{"fixture.patch":"test"}')
    with (directory / "fixture.patch").open("a") as out:
        out.write(f"--- a/{path}\n+++ b/{path}\n@@ -1 +1 @@\n-{before}\n+{after}\n")
