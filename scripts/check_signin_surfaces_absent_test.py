#!/usr/bin/env python3
"""Prove `check-signin-surfaces-absent.py` can fail, for every reason it claims.

A checker nobody has watched go red is not a check. Each case below builds a
synthetic out directory and asserts the checker's verdict, including the two
ways it could silently pass by reading nothing.
"""

from __future__ import annotations

import importlib.util
import os
import pathlib
import subprocess
import sys
import tempfile

MODULE_PATH = pathlib.Path(__file__).resolve().parent / "check-signin-surfaces-absent.py"
spec = importlib.util.spec_from_file_location("signin_surfaces", MODULE_PATH)
assert spec and spec.loader
signin_surfaces = importlib.util.module_from_spec(spec)
spec.loader.exec_module(signin_surfaces)

GOOD_BUNDLE = """
customElements.define('history-app', HistoryAppElement);
customElements.define('history-list', HistoryListElement);
customElements.define('history-synced-device-manager', HistorySyncedDeviceManagerElement);
"""


def write_bundles(root: pathlib.Path, text: str, *, only_first: bool = False) -> None:
    for index, relative in enumerate(signin_surfaces.BUNDLES):
        if only_first and index > 0:
            continue
        path = root / relative
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")


def case(name: str, text: str | None, *, only_first: bool = False) -> list[str]:
    with tempfile.TemporaryDirectory() as raw:
        root = pathlib.Path(raw)
        if text is not None:
            write_bundles(root, text, only_first=only_first)
        problems = signin_surfaces.check(root)
        print(f"  {name}: {len(problems)} problem(s)")
        return problems


def main() -> int:
    failures = 0

    # A clean bundle passes. If this ever fails, every case below is meaningless.
    problems = case("clean bundle", GOOD_BUNDLE)
    if problems:
        print(f"FAIL: a clean bundle must pass, got: {problems}", file=sys.stderr)
        failures += 1

    # Each forbidden token is caught, individually.
    for token in signin_surfaces.FORBIDDEN:
        problems = case(f"ships {token}", GOOD_BUNDLE + f"\nconst x = '{token}';\n")
        if not any(token in problem for problem in problems):
            print(f"FAIL: {token!r} was not reported: {problems}", file=sys.stderr)
            failures += 1

    # Reading nothing must not look like success.
    problems = case("no bundles at all", None)
    if len(problems) != len(signin_surfaces.BUNDLES):
        print(f"FAIL: missing bundles must fail per bundle: {problems}", file=sys.stderr)
        failures += 1

    problems = case("only one bundle built", GOOD_BUNDLE, only_first=True)
    if not problems:
        print("FAIL: a half-built output must not pass", file=sys.stderr)
        failures += 1

    # An empty or wrong file satisfies every "not present" assertion. The
    # required markers are what stop that from reading as a pass.
    problems = case("empty bundle", "")
    if not problems:
        print("FAIL: an empty bundle must not pass vacuously", file=sys.stderr)
        failures += 1

    problems = case("wrong file, no markers", "console.log('not the history bundle');")
    if not problems:
        print("FAIL: a bundle without markers must not pass vacuously", file=sys.stderr)
        failures += 1

    # The deleted browsertest's positive anchor is pinned BY NAME, not derived
    # from the module: the per-marker loop below iterates REQUIRED_MARKERS, so
    # on its own, removing a marker would silently remove its test too.
    if "history-synced-device-manager" not in signin_surfaces.REQUIRED_MARKERS:
        print("FAIL: REQUIRED_MARKERS must pin 'history-synced-device-manager', "
              "the positive anchor inherited from the deleted "
              "HistorySyncPromoIsNotRegistered browsertest", file=sys.stderr)
        failures += 1

    # Each required marker is individually load-bearing: a bundle carrying
    # every OTHER marker must still fail.
    for marker in signin_surfaces.REQUIRED_MARKERS:
        others = "\n".join(
            f"// {m}" for m in signin_surfaces.REQUIRED_MARKERS if m != marker
        )
        problems = case(f"missing marker {marker}", others + "\n")
        if not any(repr(marker) in problem for problem in problems):
            print(f"FAIL: missing marker {marker!r} not reported: {problems}",
                  file=sys.stderr)
            failures += 1

    # Freshness: a bundle older than the source patch is a stale artifact and
    # must be reported; a newer one must not be.
    with tempfile.TemporaryDirectory() as raw:
        root = pathlib.Path(raw)
        patch = root / "fake-patch.py"
        patch.write_text("# patch\n", encoding="utf-8")
        write_bundles(root, GOOD_BUNDLE)
        for bundle_relative in signin_surfaces.BUNDLES:
            os.utime(root / bundle_relative, (0, 0))
        problems = signin_surfaces.check_freshness(root, patch)
        print(f"  stale bundles vs patch: {len(problems)} problem(s)")
        if len(problems) != len(signin_surfaces.BUNDLES):
            print(f"FAIL: stale bundles must be reported per bundle: {problems}",
                  file=sys.stderr)
            failures += 1

        write_bundles(root, GOOD_BUNDLE)  # rewrites -> now newer than patch
        problems = signin_surfaces.check_freshness(root, patch)
        print(f"  fresh bundles vs patch: {len(problems)} problem(s)")
        if problems:
            print(f"FAIL: fresh bundles must not be reported stale: {problems}",
                  file=sys.stderr)
            failures += 1

        os.utime(root / signin_surfaces.BUNDLES[0], (0, 0))
        problems = signin_surfaces.check_freshness(root / "no-such-dir", patch)
        if problems:
            print("FAIL: freshness must not re-report missing bundles "
                  f"(check() owns that): {problems}", file=sys.stderr)
            failures += 1

        problems = signin_surfaces.check_freshness(root, root / "no-patch.py")
        if not problems:
            print("FAIL: a missing source patch must not read as fresh",
                  file=sys.stderr)
            failures += 1

    # main()'s exit status is the contract test-all.sh and CI consume; pin it
    # via a real subprocess so a `return 1` -> `return 0` flip goes red.
    def run_checker(root: pathlib.Path, *extra: str) -> subprocess.CompletedProcess:
        return subprocess.run(
            [sys.executable, str(MODULE_PATH), "--out-dir", str(root), *extra],
            capture_output=True,
            text=True,
        )

    with tempfile.TemporaryDirectory() as raw:
        root = pathlib.Path(raw)
        write_bundles(root, GOOD_BUNDLE)
        result = run_checker(root)
        print(f"  subprocess, clean fixture: exit {result.returncode}")
        if result.returncode != 0:
            print(f"FAIL: clean fixture must exit 0, got {result.returncode}: "
                  f"{result.stderr}", file=sys.stderr)
            failures += 1

        for bundle_relative in signin_surfaces.BUNDLES:
            os.utime(root / bundle_relative, (0, 0))
        result = run_checker(root)
        print(f"  subprocess, stale fixture: exit {result.returncode}")
        if result.returncode != 1 or "STALE" not in result.stderr:
            print(f"FAIL: stale fixture must exit 1 mentioning STALE, got "
                  f"{result.returncode}: {result.stderr}", file=sys.stderr)
            failures += 1

        result = run_checker(root, "--assume-fresh")
        print(f"  subprocess, stale fixture --assume-fresh: exit {result.returncode}")
        if result.returncode != 0:
            print(f"FAIL: --assume-fresh must skip staleness, got "
                  f"{result.returncode}: {result.stderr}", file=sys.stderr)
            failures += 1

        forbidden = signin_surfaces.FORBIDDEN[0]
        write_bundles(root, GOOD_BUNDLE + f"\nconst x = '{forbidden}';\n")
        result = run_checker(root)
        print(f"  subprocess, planted {forbidden}: exit {result.returncode}")
        if result.returncode != 1 or forbidden not in result.stderr:
            print(f"FAIL: planted forbidden token must exit 1 and name it, got "
                  f"{result.returncode}: {result.stderr}", file=sys.stderr)
            failures += 1

    if failures:
        print(f"\n{failures} self-test case(s) FAILED", file=sys.stderr)
        return 1
    print("check-signin-surfaces-absent self-test passed.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
