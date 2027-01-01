#!/usr/bin/env python3
"""Link a component build's test program again, as one file.

The dev build is a component build: changing one file relinks one small
library. A test pays for that. Each process of a browser test is the test
program itself and loads more than 500 libraries, which takes a second of
processor time before it does anything, and a test starts six processes or
more. That was five sixths of the work of a short browser test.

A snapshot is never built again, so it has no use for the small libraries.
This takes the object files they were linked from, which the snapshot holds,
and links them into the program. Nothing is compiled. The code is the same and
so are its build settings, and like the app that ships it is one image.

Libraries that are opened by name while running (ANGLE, SwiftShader, the GPUI
dylib) are not link inputs of the program and stay files of their own.

It also puts fast_clock.mm into the program, which lets the tests of a run
live faster than real time. That file explains itself.

Usage: one_image.py BUILD_DIR PROGRAM
"""

from __future__ import annotations

import os
import re
import subprocess
import sys
from pathlib import Path

CLANG = "../../third_party/llvm-build/Release+Asserts/bin/clang++"
CLOCK = "../../tangent/browser/test/fast_clock.mm"
# Nothing opens the program as a library. Without this, every process it starts
# would look up 200,000 names in every other library before its first line runs.
PRIVATE = "-Wl,-no_exported_symbols"
# What the clock has to compile for, out of the program's linker flags.
TARGET = ("--target=", "-mmacos-version-min=")
# Objects that define the same symbols as others in the program. As libraries
# they could live side by side. Any pair not named here fails the link.
LEFT_OUT = (
    # SQLite once more, for Perfetto's trace processor in Chromium's own
    # tracing tests. Everything else uses chromium_sqlite3.
    "obj/third_party/sqlite/dev_sqlite3/",
)
STEP = re.compile(r"build ([^:]+): (?:link|solink) (.*)$")
VARIABLE = re.compile(r"  (\w+) = ?(.*)$")


class LinkError(RuntimeError):
    pass


def link_steps(build: Path) -> dict[str, tuple[list[str], dict[str, str]]]:
    """Every program and library GN wrote a link step for: inputs, variables."""
    steps = {}
    for path in sorted((build / "obj").rglob("*.ninja")):
        lines = path.read_text().split("\n")
        for i, line in enumerate(lines):
            step = STEP.match(line)
            if not step:
                continue
            variables = {}
            for following in lines[i + 1:]:
                variable = VARIABLE.match(following)
                if not variable:
                    break
                variables[variable[1]] = variable[2]
            output = step[1].split()[0].removeprefix("./")
            steps[output] = (step[2].split("|")[0].split(), variables)
    return steps


def command(steps: dict, program: str) -> tuple[list[str], list[str]]:
    """The linker flags, and the contents of its response file."""
    if program not in steps:
        raise LinkError(f"no link step for {program}")
    images, pending = {}, [program]
    while pending:
        name = pending.pop()
        if name in images:
            continue
        if name not in steps:
            raise LinkError(f"no link step for {name}")
        images[name] = steps[name]
        libraries = steps[name][1].get("solibs", "").split()
        pending += [lib.removeprefix("./") for lib in reversed(libraries)]
    # Dictionaries, because a source set can be linked into several libraries
    # and the order of archives matters.
    inputs, frameworks, libs, rlibs, paths = {}, {}, {}, {}, {}
    for files, variables in images.values():
        inputs |= dict.fromkeys(f for f in files if not f.startswith(LEFT_OUT))
        words = variables.get("frameworks", "").split()
        frameworks |= dict.fromkeys(map(" ".join, zip(words[::2], words[1::2])))
        libs |= dict.fromkeys(variables.get("libs", "").split())
        rlibs |= dict.fromkeys(variables.get("rlibs", "").split())
        paths |= dict.fromkeys(w for w in variables.get("ldflags", "").split()
                               if w.startswith(("-F", "-L")))
    flags = [*paths, *steps[program][1].get("ldflags", "").split()]
    return flags, [*inputs, *frameworks, *libs, *rlibs]


def run(build: Path, *arguments: str) -> None:
    result = subprocess.run(["nice", "-n", "10", CLANG, *arguments],
                            cwd=build, capture_output=True, text=True)
    if result.returncode:
        raise LinkError(f"{arguments[-1]} failed:\n{result.stderr[:8000]}")


def link(build: Path, program: str) -> None:
    flags, contents = command(link_steps(build), program)
    clock = f"{program}.clock.o"
    target = [flag for flag in flags if flag.startswith(TARGET)]
    if "-isysroot" in flags:
        target += flags[flags.index("-isysroot"):][:2]
    run(build, *target, "-std=c++23", "-fobjc-arc", "-O1", "-fno-threadsafe-statics",
        "-fno-exceptions", "-Wno-deprecated-declarations", "-c", "-o", clock, CLOCK)
    contents = [clock, *contents]
    response = build / f"{program}.one-image.rsp"
    response.write_text("\n".join(contents) + "\n")
    made = f"{program}.one-image"
    try:
        run(build, *flags, PRIVATE, "-Wl,--error-limit=0", "-o", made, f"@{response.name}")
        os.replace(build / made, build / program)
    finally:
        (build / made).unlink(missing_ok=True)


if __name__ == "__main__":
    if len(sys.argv) != 3:
        sys.exit(__doc__.rsplit("\n\n", 1)[1].strip())
    try:
        link(Path(sys.argv[1]), sys.argv[2])
    except (LinkError, OSError) as error:
        sys.exit(f"ERROR: {error}")
