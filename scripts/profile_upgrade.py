#!/usr/bin/env python3
"""Exercise a disposable profile across two checkout-owned browser snapshots."""

from __future__ import annotations

import argparse
import json
import os
import re
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import xml.etree.ElementTree as ET

from lib import build_snapshot

ROOT = Path(__file__).resolve().parents[1]
# Each row has its own profile. Chromium's normal test launcher runs PRE_
# dependencies from the *same* executable, so select one process per leg.
SAVED = "TangentRestoreBrowserTest.SavedRowsAndFavoritesRoundTripExact"
DATA = "TangentProfileUpgradeTest.ProfileData"


def pre(test: str) -> str:
    suite, name = test.split(".")
    return f"{suite}.PRE_{name}"


def check_result(report: Path, expected: str) -> None:
    # A misspelled filter or older binary with no such test can exit zero.
    cases = ET.parse(report).findall(".//testcase")
    if len(cases) == 1:
        case = cases[0]
        actual = f"{case.get('classname')}.{case.get('name')}"
        if (actual == expected and case.get("status") == "run"
                and case.get("result") == "completed"
                and not any(case.find(tag) is not None
                            for tag in ("skipped", "failure", "error"))):
            return
    raise RuntimeError(f"Expected exactly one passing test: {expected}")


def launch(snapshot: Path, profile: Path, test: str, report: Path, env: dict) -> None:
    print(f"{snapshot.name}  {test}", flush=True)
    args = [ROOT / "scripts/test-browser.sh", snapshot,
            "--single-process-tests", f"--user-data-dir={profile}",
            f"--gtest_filter={test}", f"--gtest_output=xml:{report}"]
    # Bound cold starts as well as test bodies. Terminate only the isolated
    # test process group before the temporary profile can be reclaimed.
    with subprocess.Popen(args, env=env, start_new_session=True) as process:
        try:
            code = process.wait(timeout=480)
        except (subprocess.TimeoutExpired, KeyboardInterrupt):
            os.killpg(process.pid, signal.SIGKILL)
            raise
    if code:
        raise RuntimeError(f"{test} exited with {code}")
    check_result(report, test)


def revision(snapshot: Path) -> str:
    manifest = build_snapshot.read_manifest(snapshot)
    if manifest["dirty"]:
        raise RuntimeError(f"Uncommitted snapshot: {snapshot.name}")
    print(f"{snapshot.name}  {manifest['head']}", flush=True)
    return manifest["head"]


def exercise(before: Path, candidate: Path) -> None:
    if before == candidate or revision(before) == revision(candidate):
        raise RuntimeError("Select two different browser revisions for an upgrade")
    env = dict(os.environ, TANGENT_TEST_DISPLAY="offscreen",
               TANGENT_UPGRADE_FROM=str(before), TANGENT_UPGRADE_TO=str(candidate))
    for test, seed, first, oracle in (
        (SAVED, pre(SAVED), SAVED, "TangentSavedRestartOracle.txt"),
        (DATA, pre(pre(DATA)), pre(DATA), "TangentUpgradeExtension.txt"),
    ):
        with tempfile.TemporaryDirectory(prefix="tangent-upgrade-") as directory:
            root = Path(directory).resolve()
            profile = root / "profile"
            profile.mkdir()
            original = None
            original_directory = None
            for leg, (snapshot, name) in enumerate(
                    ((before, seed), (candidate, first), (candidate, test))):
                launch(snapshot, profile, name, root / f"{leg}.xml", env)
                directories = [p for p in profile.iterdir() if p.is_dir() and
                               re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", p.name)]
                if len(directories) != 1 or (leg and directories[0] != original_directory):
                    raise RuntimeError(f"{name} lost or replaced the profile directory")
                original_directory = directories[0]
                identity = (original_directory / oracle).read_bytes()
                if not identity.strip() or (leg and identity != original):
                    raise RuntimeError(f"{name} lost or replaced the original IDs")
                original = identity
                prefs = json.loads((original_directory / "Secure Preferences").read_bytes())
                if prefs.get("prefs", {}).get("preference_reset_time"):
                    raise RuntimeError(f"{name} reset protected preferences")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("before", help="snapshot that writes the original profiles")
    parser.add_argument("candidate", help="snapshot to open them twice")
    args = parser.parse_args()
    try:
        before, candidate = (build_snapshot.resolve(ROOT, name)
                             for name in (args.before, args.candidate))
        exercise(before, candidate)
    except (build_snapshot.SnapshotError, OSError, KeyError, ValueError,
            RuntimeError, ET.ParseError, subprocess.TimeoutExpired) as error:
        print(f"Profile upgrade failed: {error}", file=sys.stderr)
        return 1
    print("PASS: saved rows, favourites, cookies, extension and local storage survived both launches")
    return 0


if __name__ == "__main__":
    sys.exit(main())
