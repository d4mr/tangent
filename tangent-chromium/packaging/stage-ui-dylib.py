#!/usr/bin/env python3
"""Atomically stage Cargo's release dylib as a GN-generated framework input.

GN passes the source as `//tangent/packaging/libtangent_ui.dylib`: a tracked
relative symlink to `../../tangent-ui/target/release/libtangent_ui.dylib`.
Reached through the tree's `tangent` link, it always names the dylib of the
checkout the shared Chromium tree currently serves, and Siso sees it as an
ordinary input. An absolute path would keep naming the first checkout that built,
and a switch to another worktree would ship the old dylib.
"""

import argparse
import os
from pathlib import Path
import shutil
import sys


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--source", type=Path, required=True)
    parser.add_argument("--output", type=Path, required=True)
    args = parser.parse_args()

    source = args.source
    # Never resolve: a symlink left at the output must be replaced, not
    # followed into some checkout's Cargo output and overwritten there.
    output = args.output.absolute()

    if not source.is_file():
        print(
            f"ERROR: {source} resolves to no dylib "
            f"({os.path.realpath(source)}); scripts/build-chromium.sh chrome "
            "must build Rust before GN packages the framework.",
            file=sys.stderr,
        )
        return 1

    output.parent.mkdir(parents=True, exist_ok=True)
    temporary = output.with_name(f"{output.name}.tmp.{os.getpid()}")
    try:
        shutil.copy2(source, temporary)
        temporary.chmod(0o755)
        temporary.replace(output)
    finally:
        temporary.unlink(missing_ok=True)

    if source.read_bytes() != output.read_bytes():
        print("ERROR: staged GPUI dylib differs from Cargo output.", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
