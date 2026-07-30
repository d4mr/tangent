#!/usr/bin/env python3
"""Fail if a Tangent test suite exists in source but the test runner never runs it.

`scripts/test-all.sh` selects tests with a `--gtest_filter` allowlist of suite
prefixes. An allowlist silently omits anything nobody remembered to add, and the
omission is invisible: the suite compiles, links, and reports nothing. It looks
exactly like a suite that passes.

That is not hypothetical. `SpaceSelectionRequestReceiptTest` -- the entire
receipt suite for the FTUX space-selection completion path -- matched none of
`BoostRegistry*`, `Workspace*`, `ExtensionTopology*`, `*TangentSavedTab*`,
`*Tangent*`, `ProfileRestoreGate*` or `SpaceRegistry*`, so it had never run
once. It was the THIRD
false-verification defect found that day, after a runner that tested stale
binaries and a wiring gate that could not fail.

So the filter is no longer trusted to be complete -- it is checked. This walks
our own test sources, extracts every suite name gtest will register, and asserts
each one is matched by the filter the runner actually uses. Adding a suite whose
name does not fit the allowlist now breaks the build instead of quietly
disappearing.
"""

import fnmatch
import re
import sys
from pathlib import Path

# Suite names come from the gtest macros we actually use.
SUITE_RE = re.compile(
    r"\b(?:TEST|TEST_F|TEST_P|IN_PROC_BROWSER_TEST_F|IN_PROC_BROWSER_TEST_P)"
    r"\s*\(\s*([A-Za-z_][A-Za-z0-9_]*)\s*,",
    re.MULTILINE,
)
# The runner's filter lives in one place; read it rather than duplicating it.
FILTER_RE = re.compile(
    r"(unit_tests|tangent_browser_tests).*?--gtest_filter='([^']+)'",
    re.DOTALL,
)


def repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


def source_suites(root: Path) -> dict[str, tuple[str, str]]:
    """Suite name -> (file, binary), across our own test sources."""
    suites: dict[str, tuple[str, str]] = {}
    for path in (root / "tangent-chromium").rglob("*"):
        if path.suffix not in {".cc", ".mm"}:
            continue
        name = path.name
        if "unittest" not in name and "browsertest" not in name:
            continue
        binary = (
            "tangent_browser_tests" if "browsertest" in name else "unit_tests"
        )
        for match in SUITE_RE.finditer(path.read_text(errors="replace")):
            suites.setdefault(
                match.group(1), (str(path.relative_to(root)), binary)
            )
    return suites


def runner_filters(root: Path) -> dict[str, list[str]]:
    """gtest_filter patterns keyed by the binary that actually receives them."""
    runner = root / "scripts" / "test-all.sh"
    patterns: dict[str, list[str]] = {}
    for match in FILTER_RE.finditer(runner.read_text()):
        patterns[match.group(1)] = match.group(2).split(":")
    return patterns


def main() -> int:
    root = repo_root()
    patterns = runner_filters(root)
    if set(patterns) != {"unit_tests", "tangent_browser_tests"}:
        print("ERROR: found no --gtest_filter in scripts/test-all.sh; this gate "
              "must verify both unit_tests and tangent_browser_tests",
              file=sys.stderr)
        return 1

    suites = source_suites(root)
    if not suites:
        print("ERROR: found no test suites in tangent-chromium; the extraction "
              "is broken, not the tree", file=sys.stderr)
        return 1

    # A suite is covered if any pattern matches it. gtest matches on the full
    # `Suite.Test` name, so a bare `Foo*` pattern covers suite `Foo`; compare
    # against the suite name with a trailing dot to mirror that.
    unmatched = sorted(
        f"{name}  ({where})"
        for name, (where, binary) in suites.items()
        if not any(
            fnmatch.fnmatch(name, pattern) or fnmatch.fnmatch(f"{name}.", pattern)
            for pattern in patterns[binary]
        )
    )

    if unmatched:
        print(
            f"ERROR: {len(unmatched)} Tangent test suite(s) exist in source but "
            f"the runner never\n"
            f"       runs them. They compile, link, and report nothing -- which "
            f"is indistinguishable\n"
            f"       from passing.\n",
            file=sys.stderr,
        )
        for entry in unmatched:
            print(f"  - {entry}", file=sys.stderr)
        print(
            "\n       Fix: extend the --gtest_filter in scripts/test-all.sh, or "
            "rename the suite\n"
            "       to fit the existing allowlist.",
            file=sys.stderr,
        )
        return 1

    print(f"OK: all {len(suites)} Tangent test suite(s) are matched by the "
          f"runner's filter")
    return 0


if __name__ == "__main__":
    sys.exit(main())
