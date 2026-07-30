#!/usr/bin/env python3
"""Atomically stage Cargo's release dylib as a GN-generated framework input."""

import argparse
import os
from pathlib import Path
import shutil
import sys


def _escape_depfile(path: Path) -> str:
    return str(path).replace("$", "$$").replace(" ", "\\ ")


def main() -> int:
    parser = argparse.ArgumentParser()
    parser.add_argument("--output", type=Path, required=True)
    parser.add_argument("--depfile", type=Path, required=True)
    args = parser.parse_args()

    project_root = Path(__file__).resolve().parents[2]
    source = project_root / "tangent-ui/target/release/libtangent_ui.dylib"
    output_depfile_path = args.output
    output = args.output.resolve()
    depfile = args.depfile.resolve()

    if not source.is_file():
        print(
            f"ERROR: {source} is missing; scripts/build-chromium.sh chrome "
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

    depfile.parent.mkdir(parents=True, exist_ok=True)
    depfile.write_text(
        f"{_escape_depfile(output_depfile_path)}: {_escape_depfile(source)}\n",
        encoding="utf-8",
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
