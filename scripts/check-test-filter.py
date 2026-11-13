#!/usr/bin/env python3
"""Fail if a Tangent test suite cannot actually run through the test runner.

`scripts/test-all.sh` selects tests with a `--gtest_filter` allowlist of suite
prefixes. An allowlist silently omits anything nobody remembered to add, and the
omission is invisible: the suite compiles, links, and reports nothing. It looks
exactly like a suite that passes.

That is not hypothetical. `SpaceSelectionRequestReceiptTest` -- the entire
receipt suite for the FTUX space-selection completion path -- matched none of
`Workspace*`, `ExtensionTopology*`, `*TangentSavedTab*`,
`*Tangent*`, `ProfileRestoreGate*` or `SpaceRegistry*`, so it had never run
once. It was the THIRD
false-verification defect found that day, after a runner that tested stale
binaries and a wiring gate that could not fail.

So neither the filter nor the build graph is trusted to be complete. This walks
our own test sources, extracts every suite name, asks each built test binary
what gtest actually registered, and then checks the runner's filter. The binary
listing is the linkage receipt: a source-only scan cannot prove a BUILD.gn edge
exists. A missing or stale binary therefore fails closed instead of reporting a
vacuous success.
"""

import fnmatch
import re
import subprocess
import sys
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
from chromium_tree import shared_chromium_dir  # noqa: E402

# Suite names come from the gtest macros we actually use.
SUITE_RE = re.compile(
    r"\b(?:TEST|TEST_F|TEST_P|IN_PROC_BROWSER_TEST_F|IN_PROC_BROWSER_TEST_P)"
    r"\s*\(\s*([A-Za-z_][A-Za-z0-9_]*)\s*,",
    re.MULTILINE,
)
# The runner's filter lives in one place; read it rather than duplicating it.
# A filter is single-quoted, or double-quoted around `$NAME` references to
# single-quoted assignments in the runner (a list two runs share).
FILTER_RE = re.compile(
    r"(unit_tests|tangent_browser_tests).*?--gtest_filter=(['\"])(.+?)\2",
    re.DOTALL,
)
ASSIGNMENT_RE = re.compile(r"^([A-Z_][A-Z0-9_]*)='([^']*)'$", re.MULTILINE)
REFERENCE_RE = re.compile(r"\$\{?([A-Z_][A-Z0-9_]*)\}?")
LISTED_SUITE_RE = re.compile(
    r"^([A-Za-z_][A-Za-z0-9_/]*)\.(?:\s+#.*)?$", re.MULTILINE
)
TEST_BINARIES = ("unit_tests", "tangent_browser_tests")


def repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


def source_suites(root: Path) -> dict[tuple[str, str], str]:
    """(suite name, binary) -> source file, across our own test sources."""
    suites: dict[tuple[str, str], str] = {}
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
                (match.group(1), binary), str(path.relative_to(root))
            )
    return suites


def runner_filters(root: Path) -> dict[str, list[str]]:
    """gtest_filter patterns keyed by the binary that actually receives them."""
    runner = root / "scripts" / "test-all.sh"
    text = runner.read_text()
    assignments = dict(ASSIGNMENT_RE.findall(text))
    patterns: dict[str, list[str]] = {}
    for match in FILTER_RE.finditer(text):
        value = match.group(3)
        if match.group(2) == '"':
            value = REFERENCE_RE.sub(
                lambda ref: assignments.get(ref.group(1), ref.group(0)), value)
            if "$" in value:
                raise RuntimeError(
                    f"scripts/test-all.sh filter `{match.group(3)}` names a "
                    "variable that is not a single-quoted assignment")
        # Every run of a binary contributes: a suite one run excludes and a
        # later run selects is still run.
        patterns.setdefault(match.group(1), []).extend(value.split(":"))
    return patterns


def listed_suites(root: Path, binary: str) -> set[str]:
    """Return source-style suite names registered in a built gtest binary."""
    path = shared_chromium_dir(root) / "src" / "out" / "Tangent" / binary
    if not path.is_file():
        raise RuntimeError(
            f"built test binary is missing: {path}; "
            "build the test targets before running this linkage gate"
        )
    if not (path.stat().st_mode & 0o111):
        raise RuntimeError(
            f"built test binary is not executable: {path}"
        )
    try:
        result = subprocess.run(
            [str(path), "--gtest_list_tests"],
            cwd=root,
            capture_output=True,
            text=True,
            check=False,
            timeout=120,
        )
    except (OSError, subprocess.TimeoutExpired) as error:
        raise RuntimeError(
            f"could not list tests from {path}: {error}"
        ) from error
    if result.returncode != 0:
        detail = result.stderr.strip() or result.stdout.strip() or (
            f"exit status {result.returncode}"
        )
        raise RuntimeError(
            f"{path} --gtest_list_tests failed: {detail}"
        )

    registered: set[str] = set()
    for listed in LISTED_SUITE_RE.findall(result.stdout):
        # Parameterized suites list as Prefix/Suite; typed suites as Suite/N.
        # Retain every component so either representation proves registration.
        registered.add(listed)
        registered.update(listed.split("/"))
    return registered


def main() -> int:
    root = repo_root()
    try:
        patterns = runner_filters(root)
    except RuntimeError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1
    if set(patterns) != set(TEST_BINARIES):
        print("ERROR: found no --gtest_filter in scripts/test-all.sh; this gate "
              "must verify both unit_tests and tangent_browser_tests",
              file=sys.stderr)
        return 1

    suites = source_suites(root)
    if not suites:
        print("ERROR: found no test suites in tangent-chromium; the extraction "
              "is broken, not the tree", file=sys.stderr)
        return 1

    registered: dict[str, set[str]] = {}
    try:
        for binary in TEST_BINARIES:
            registered[binary] = listed_suites(root, binary)
    except RuntimeError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1

    unregistered = sorted(
        f"{name}  ({where}; expected in {binary})"
        for (name, binary), where in suites.items()
        if name not in registered[binary]
    )
    if unregistered:
        print(
            f"ERROR: {len(unregistered)} Tangent test suite(s) exist in source "
            "but are not registered\n"
            "       in the built test binary. The source may be missing from "
            "BUILD.gn, or the\n"
            "       binary may be stale.\n",
            file=sys.stderr,
        )
        for entry in unregistered:
            print(f"  - {entry}", file=sys.stderr)
        print(
            "\n       Fix: wire the source into the correct test target and "
            "rebuild it.",
            file=sys.stderr,
        )
        return 1

    # A suite is covered if any pattern matches it. gtest matches on the full
    # `Suite.Test` name, so a bare `Foo*` pattern covers suite `Foo`; compare
    # against the suite name with a trailing dot to mirror that.
    unmatched = sorted(
        f"{name}  ({where})"
        for (name, binary), where in suites.items()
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

    print(
        f"OK: all {len(suites)} Tangent test suite(s) are registered in their "
        "built binary and matched by the runner's filter"
    )
    return 0


if __name__ == "__main__":
    sys.exit(main())
