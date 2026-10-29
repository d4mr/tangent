#!/usr/bin/env python3
"""Where the one shared Chromium tree lives, and which checkout it serves.

Every Tangent checkout -- the main one and every git worktree of it -- builds
in ONE Chromium tree. A tree per worktree costs ~40 GB plus an output
directory, and the tree can never move: Siso keys its build record by absolute
path, so a moved tree rebuilds all of its ~70,000 steps. The tree stays where
the main checkout fetched it, `<main checkout>/chromium`, and is re-pointed at whichever
checkout builds next (scripts/point-chromium-tree.py).

`TANGENT_CHROMIUM_DIR` overrides the location (the directory holding `src/`
and `.gclient`). A directory that is not a git checkout at all -- a test
fixture -- uses its own `chromium/`.

Usage: chromium_tree.py CHECKOUT    prints the tree's physical chromium/ path
"""

from __future__ import annotations

import os
import subprocess
import sys
from pathlib import Path


def shared_chromium_dir(checkout: Path) -> Path:
    """The physical path of the shared tree's chromium/ directory.

    Physical, because Siso's exec root must be the same string whichever
    checkout started the build.
    """
    override = os.environ.get("TANGENT_CHROMIUM_DIR")
    if override:
        return Path(override).resolve()
    try:
        common = subprocess.run(
            ["git", "-C", str(checkout), "rev-parse",
             "--path-format=absolute", "--git-common-dir"],
            capture_output=True, text=True, check=True,
        ).stdout.strip()
    except (subprocess.CalledProcessError, FileNotFoundError):
        return (checkout / "chromium").resolve()
    # The common git dir is the MAIN checkout's .git for every worktree.
    return (Path(common).parent / "chromium").resolve()


def pointed_checkout(chromium_src: Path) -> Path | None:
    """The checkout the tree currently serves, read from its `tangent` link.

    The link is the record: nothing else stores it, so nothing can disagree
    with it. None when the link is missing or does not resolve to a
    checkout's tangent-chromium/.
    """
    link = chromium_src / "tangent"
    if not link.is_symlink():
        return None
    target = link.resolve()
    if target.name != "tangent-chromium" or not target.is_dir():
        return None
    return target.parent


def main() -> int:
    if len(sys.argv) != 2:
        print(f"usage: {Path(sys.argv[0]).name} CHECKOUT", file=sys.stderr)
        return 2
    print(shared_chromium_dir(Path(sys.argv[1]).resolve()))
    return 0


if __name__ == "__main__":
    sys.exit(main())
