#!/usr/bin/env python3

import shutil
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path


CHECKER = Path(__file__).with_name("check-wiring-complete.py")


class WiringCompletenessTest(unittest.TestCase):
    def make_fixture(self) -> Path:
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        (root / "scripts").mkdir()
        (root / "tangent-chromium" / "patches").mkdir(parents=True)
        shutil.copy2(CHECKER, root / "scripts" / CHECKER.name)
        (root / "scripts" / "apply-chromium-compat.py").write_text("")
        (root / "tangent-chromium" / "patches" / "apply-wiring.py").write_text(
            textwrap.dedent(
                """\
                import pathlib
                import sys
                src = pathlib.Path(sys.argv[1])
                path = src / "chrome/browser/ui/browser.cc"
                text = path.read_text()
                path.write_text(text.replace("upstream\\n", "wired\\n"))
                """
            )
        )
        chromium = root / "chromium" / "src"
        (chromium / "chrome" / "browser" / "ui").mkdir(parents=True)
        target = chromium / "chrome" / "browser" / "ui" / "browser.cc"
        target.write_text("upstream\n")
        subprocess.run(["git", "init", "-q"], cwd=chromium, check=True)
        subprocess.run(["git", "add", "."], cwd=chromium, check=True)
        subprocess.run(
            [
                "git",
                "-c",
                "user.name=Tangent Test",
                "-c",
                "user.email=test@example.invalid",
                "commit",
                "-qm",
                "baseline",
            ],
            cwd=chromium,
            check=True,
        )
        return root

    def run_checker(self, root: Path) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["python3", str(root / "scripts" / CHECKER.name)],
            cwd=root,
            text=True,
            capture_output=True,
        )

    def test_extra_hunk_in_wired_file_fails(self) -> None:
        root = self.make_fixture()
        target = root / "chromium/src/chrome/browser/ui/browser.cc"
        target.write_text("wired\nuncaptured\n")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_untracked_stock_file_fails(self) -> None:
        root = self.make_fixture()
        target = root / "chromium/src/chrome/browser/ui/untracked.cc"
        target.write_text("not reproducible\n")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_untracked_non_allowlisted_build_input_fails(self) -> None:
        root = self.make_fixture()
        target = root / "chromium/src/chrome/browser/ui/local_only.inc"
        target.write_text("not reproducible\n")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_missing_wired_file_fails(self) -> None:
        root = self.make_fixture()
        # The local checkout remains pristine while replay applies "wired".
        # Missing behavior-only wiring is divergence even though git status
        # has no modified file to enumerate.
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_missing_checkout_fails(self) -> None:
        root = self.make_fixture()
        shutil.rmtree(root / "chromium")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
