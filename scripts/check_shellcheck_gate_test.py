#!/usr/bin/env python3
"""Prove check.sh's shellcheck gate fires on an unassigned variable reference.

This drives the defect the gate exists for -- a reference to `$BUILD_TARGET`
where only the `BUILD_TARGETS` array is assigned -- and asserts shellcheck
rejects it under the same narrow
`--include` list check.sh uses. It also asserts the corrected form passes, so
the gate cannot pass by rejecting everything.
"""

from __future__ import annotations

import subprocess
import sys
import tempfile
from pathlib import Path

# Keep in lockstep with check.sh.
INCLUDE = "--include=SC2153,SC2154"

BROKEN = """#!/bin/bash
set -euo pipefail
BUILD_TARGETS=("$@")
if [ "${#BUILD_TARGETS[@]}" -eq 0 ]; then
    BUILD_TARGETS=("chrome")
fi
if [ "$BUILD_TARGET" = "chrome" ]; then
    echo "building chrome"
fi
"""

FIXED = """#!/bin/bash
set -euo pipefail
BUILD_TARGETS=("$@")
if [ "${#BUILD_TARGETS[@]}" -eq 0 ]; then
    BUILD_TARGETS=("chrome")
fi
for target in "${BUILD_TARGETS[@]}"; do
    if [ "$target" = "chrome" ]; then
        echo "building chrome"
    fi
done
"""

# The other half of the class: a read of a name never assigned anywhere.
# Deliberately lowercase: shellcheck assumes an ALL-CAPS unassigned name is an
# environment variable and stays silent, so SC2154 covers lowercase locals
# only. An all-caps typo is caught only when a similar name IS assigned nearby,
# which is SC2153 above.
UNASSIGNED = """#!/bin/bash
set -euo pipefail
echo "$tangent_never_assigned_anywhere"
"""

# Proof of the boundary just described.
UNASSIGNED_UPPERCASE_NOT_COVERED = """#!/bin/bash
set -euo pipefail
echo "$TANGENT_NEVER_ASSIGNED_ANYWHERE"
"""


def shellcheck(source: str) -> subprocess.CompletedProcess[str]:
    with tempfile.TemporaryDirectory() as tmp:
        script = Path(tmp) / "candidate.sh"
        script.write_text(source)
        return subprocess.run(
            ["shellcheck", INCLUDE, str(script)],
            capture_output=True, text=True,
        )


def main() -> int:
    failures: list[str] = []

    broken = shellcheck(BROKEN)
    if broken.returncode == 0:
        failures.append(
            "shellcheck ACCEPTED a reference to $BUILD_TARGET when only "
            "BUILD_TARGETS is assigned; the gate cannot catch the merge "
            "defect it exists for")
    elif "SC2153" not in broken.stdout:
        failures.append(
            f"expected SC2153 for the misspelled array reference, got:\n"
            f"{broken.stdout}")

    unassigned = shellcheck(UNASSIGNED)
    if unassigned.returncode == 0:
        failures.append(
            "shellcheck ACCEPTED a read of a never-assigned lowercase "
            "variable; SC2154 is not actually enabled")

    # Not a defect to fix -- a boundary to keep documented. If a future
    # shellcheck starts flagging this, the comments above are stale.
    uppercase = shellcheck(UNASSIGNED_UPPERCASE_NOT_COVERED)
    if uppercase.returncode != 0:
        failures.append(
            "shellcheck now flags an ALL-CAPS never-assigned variable. That is "
            "an improvement, but the coverage note in this file and in check.sh "
            "says it does not -- update both")

    fixed = shellcheck(FIXED)
    if fixed.returncode != 0:
        failures.append(
            "shellcheck REJECTED the corrected loop, so the gate would fail on "
            f"sound code:\n{fixed.stdout}")

    if failures:
        print("SHELLCHECK GATE SELF-TEST FAILED:", file=sys.stderr)
        for failure in failures:
            print(f"  - {failure}", file=sys.stderr)
        return 1
    print("OK: shellcheck gate rejects unassigned-variable reads and accepts "
          "the corrected form")
    return 0


if __name__ == "__main__":
    sys.exit(main())
