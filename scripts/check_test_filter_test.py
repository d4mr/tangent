#!/usr/bin/env python3

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


CHECKER = Path(__file__).with_name("check-test-filter.py")


class TestFilterCoverageTest(unittest.TestCase):
    def test_browser_suite_cannot_be_covered_by_the_unit_binary_filter(self) -> None:
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        (root / "scripts").mkdir()
        (root / "tangent-chromium" / "browser").mkdir(parents=True)
        shutil.copy2(CHECKER, root / "scripts" / CHECKER.name)
        (root / "scripts" / "test-all.sh").write_text(
            "\n".join(
                [
                    "out/unit_tests --gtest_filter='*Tangent*'",
                    "out/tangent_browser_tests --gtest_filter='Tangent*'",
                ]
            )
        )
        (
            root
            / "tangent-chromium"
            / "browser"
            / "foo_tangent_browsertest.cc"
        ).write_text(
            "IN_PROC_BROWSER_TEST_F(FooTangentBar, RunsOnlyInBrowserBinary) {}"
        )

        result = subprocess.run(
            ["python3", str(root / "scripts" / CHECKER.name)],
            cwd=root,
            text=True,
            capture_output=True,
        )

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
