#!/usr/bin/env python3
"""Apply idempotent upstream compatibility fixes to the pinned Chromium tree.

A compatibility fix is a backport of an upstream Chromium change that a newer
host toolchain needs before the pin includes it. Each entry in BACKPORTS
removes one exact span. Once a pin contains the upstream change the span is
gone, the entry becomes a no-op, and `scripts/chromium-drift-report.py`
reports it as DROPPABLE so the next pin bump deletes it.

Currently empty: Chromium 156 contains upstream change 8025516 (the Xcode 27
kSBXProfilePureComputation removal), the only backport carried at 150.
"""

from pathlib import Path
import sys

# (path relative to chromium/src, exact text to remove, description)
BACKPORTS: list[tuple[str, str, str]] = []


def remove_exact(path: Path, text: str, description: str) -> bool:
    contents = path.read_text()
    if text not in contents:
        return False
    if contents.count(text) != 1:
        raise RuntimeError(f"expected exactly one {description} in {path}")
    path.write_text(contents.replace(text, ""))
    print(f"Applied {description}: {path}")
    return True


def main() -> int:
    chromium_src = Path(sys.argv[1] if len(sys.argv) > 1 else "chromium/src")
    if not chromium_src.is_dir():
        print(f"ERROR: Chromium source not found at {chromium_src}", file=sys.stderr)
        return 1

    for relative, text, description in BACKPORTS:
        path = chromium_src / relative
        if not path.is_file():
            print(f"ERROR: {description}: {path} does not exist", file=sys.stderr)
            return 1
        remove_exact(path, text, description)
    return 0


if __name__ == "__main__":
    raise SystemExit(main())
