#!/usr/bin/env python3
"""Applying the wiring twice must be a no-op, for every edit.

Every build re-applies the checkout's wiring to the shared tree
(point-chromium-tree.py), so an edit that changes an already-wired file
grows on each run. That happened (2026-10-30): a TRANSITION whose old text
was a prefix of its own replacement added one more duplicate include to
browser_tabrestore.cc every time the wiring ran.

The test replays both wiring gateways over pristine Chromium HEAD files in a
temporary tree (check-wiring-complete.py's replay), runs them a second time,
and fails on any byte that changed. It reads the Chromium checkout through
git only; the real tree is never written.
"""

from __future__ import annotations

import difflib
import importlib.util
import shutil
import sys
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
ROOT = SCRIPTS.parent
_spec = importlib.util.spec_from_file_location(
    "check_wiring_complete", SCRIPTS / "check-wiring-complete.py")
assert _spec and _spec.loader
checker = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(checker)


def tree_bytes(tree: Path) -> dict[str, bytes]:
    return {
        str(path.relative_to(tree)): path.read_bytes()
        for path in sorted(tree.rglob("*")) if path.is_file()
    }


class ApplyWiringIdempotentTest(unittest.TestCase):
    def test_second_application_changes_nothing(self) -> None:
        chromium_src = checker.shared_chromium_dir(ROOT) / "src"
        self.assertTrue(
            (chromium_src / ".git").exists(),
            f"no Chromium checkout at {chromium_src}: run "
            "./scripts/fetch-chromium.sh (a missing tree is a failure, not "
            "a skip)")
        replay = checker.replay_wiring(
            ROOT, chromium_src, checker.wired_files(ROOT))
        self.addCleanup(shutil.rmtree, replay, ignore_errors=True)
        once = tree_bytes(replay)
        self.assertTrue(once, "the replay materialized no files")

        checker.run_wiring_gateways(ROOT, replay)
        twice = tree_bytes(replay)

        changed = sorted(
            path for path in once.keys() | twice.keys()
            if once.get(path) != twice.get(path))
        report = []
        for path in changed:
            report.extend(difflib.unified_diff(
                once.get(path, b"").decode("utf-8", "replace").splitlines(),
                twice.get(path, b"").decode("utf-8", "replace").splitlines(),
                f"once/{path}", f"twice/{path}", n=1, lineterm=""))
        self.assertEqual(
            changed, [],
            "a second application of the wiring changed these files:\n"
            + "\n".join(report[:80]))


if __name__ == "__main__":
    sys.exit(unittest.main())
