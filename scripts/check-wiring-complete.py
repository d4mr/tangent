#!/usr/bin/env python3
"""Fail if the Chromium checkout carries edits that this repo cannot reproduce.

`/chromium/` is gitignored. Our own code lives at `chromium/src/tangent`, a
symlink to `tangent-chromium/`, and is therefore tracked normally. But surgical
edits to STOCK Chromium files are tracked only by being encoded as tuples in
`tangent-chromium/patches/apply-wiring.py` (or, for the two narrow upstream
compatibility fixes, `scripts/apply-chromium-compat.py`).

Without this check a stock file could be edited, built against and tested
against while the edit exists on one machine only. That build passes there, and
the tracked half does not compile anywhere else.

The check is deliberately cheap: it compares the SET of stock files modified in
the Chromium tree against the SET of files any wiring script mentions. No
Chromium build, no network, no destructive tree manipulation -- it can run on
any machine that has a checkout, in under a second, before every merge.

KNOWN LIMIT, stated rather than hidden: this catches an entirely UNCAPTURED
file, which is the failure that actually happened. It does not catch extra
uncaptured hunks inside a file that already has some wiring entries. Closing
that needs a reproduce-from-pristine run (revert the file, re-run the wiring,
diff), which is destructive and slow, and belongs in the release pipeline
rather than in a pre-merge gate.
"""

import re
import subprocess
import sys
from pathlib import Path


def repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


def modified_stock_files(chromium_src: Path) -> list[str]:
    """Stock Chromium files with local modifications.

    `tangent/` is excluded: it is the symlink to our own tracked tree, so its
    contents are not fork divergence at all. Untracked files are excluded too
    -- adding a NEW file under chromium/src is how nothing is done here, and a
    stray build artifact should not fail the gate.
    """
    try:
        out = subprocess.run(
            ["git", "-C", str(chromium_src), "status", "--porcelain"],
            capture_output=True, text=True, check=True,
        ).stdout
    except (subprocess.CalledProcessError, FileNotFoundError) as error:
        sys.exit(f"ERROR: cannot read the Chromium checkout at {chromium_src}: {error}")

    modified = []
    for line in out.splitlines():
        if not line or line.startswith("??"):
            continue
        path = line[3:].strip()
        # Renames read "old -> new"; the new path is what matters.
        if " -> " in path:
            path = path.split(" -> ", 1)[1]
        if path.startswith("tangent/"):
            continue
        modified.append(path)
    return sorted(modified)


def wired_files(root: Path) -> set[str]:
    """Every stock path any wiring script names.

    Parsed by regex rather than by importing the scripts: importing would run
    module-level code, and this gate must be safe to run at any time.
    """
    wired: set[str] = set()
    sources = [
        root / "tangent-chromium" / "patches" / "apply-wiring.py",
        root / "scripts" / "apply-chromium-compat.py",
    ]
    path_re = re.compile(r"[\"']((?:[\w.+-]+/)+[\w.+-]+\.(?:cc|mm|h|gn|gni))[\"']")
    for source in sources:
        if not source.is_file():
            continue
        for match in path_re.finditer(source.read_text()):
            candidate = match.group(1)
            # Skip our own tree and GN label targets (`//tangent/...`).
            if candidate.startswith(("tangent/", "//")):
                continue
            wired.add(candidate)
    return wired


def main() -> int:
    root = repo_root()
    chromium_src = root / "chromium" / "src"
    if not chromium_src.is_dir():
        print(f"SKIP: no Chromium checkout at {chromium_src}")
        return 0

    modified = modified_stock_files(chromium_src)
    wired = wired_files(root)
    uncaptured = [path for path in modified if path not in wired]

    if uncaptured:
        print(
            "ERROR: the Chromium checkout carries edits this repo cannot "
            "reproduce.\n"
            "       These files are modified but appear in no wiring script, so "
            "they exist\n"
            "       ONLY on this machine. A fresh checkout, CI, or another "
            "developer gets a\n"
            "       tree without them — and any tracked code depending on them "
            "will not build.\n",
            file=sys.stderr,
        )
        for path in uncaptured:
            print(f"  - {path}", file=sys.stderr)
        print(
            "\n       Fix: encode each edit in "
            "tangent-chromium/patches/apply-wiring.py,\n"
            "       or revert it. Then verify by reverting the file to pristine, "
            "re-running\n"
            "       the wiring, and confirming the diff comes back identical.",
            file=sys.stderr,
        )
        return 1

    print(f"OK: {len(modified)} modified stock Chromium file(s), all covered by "
          f"a wiring script")
    return 0


if __name__ == "__main__":
    sys.exit(main())
