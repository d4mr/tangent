#!/usr/bin/env python3

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


CHECKER = Path(__file__).with_name("check-test-filter.py")
TREE_LIB = Path(__file__).with_name("lib") / "chromium_tree.py"


class TestFilterCoverageTest(unittest.TestCase):
    def make_fixture(
        self,
        *,
        source_suite: str = "FooTangentTest",
        unit_suites: tuple[str, ...] = (),
        browser_suites: tuple[str, ...] = (),
    ) -> Path:
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        (root / "scripts").mkdir()
        (root / "tangent-chromium" / "browser").mkdir(parents=True)
        (root / "chromium" / "src" / "out" / "Tangent").mkdir(parents=True)
        shutil.copy2(CHECKER, root / "scripts" / CHECKER.name)
        # Not a git checkout, so the tree resolves to the fixture's chromium/.
        (root / "scripts" / "lib").mkdir()
        shutil.copy2(TREE_LIB, root / "scripts" / "lib" / TREE_LIB.name)
        (root / "scripts" / "test-all.sh").write_text(
            "\n".join(
                [
                    "out/unit_tests --gtest_filter='*Tangent*'",
                    "out/tangent_browser_tests --gtest_filter='*Tangent*'",
                ]
            )
        )
        (
            root / "tangent-chromium" / "browser" / "foo_tangent_unittest.cc"
        ).write_text(f"TEST({source_suite}, IsRegistered) {{}}")
        self.write_fake_gtest(root, "unit_tests", unit_suites)
        self.write_fake_gtest(root, "tangent_browser_tests", browser_suites)
        return root

    def write_fake_gtest(
        self, root: Path, binary: str, suites: tuple[str, ...]
    ) -> None:
        path = root / "chromium" / "src" / "out" / "Tangent" / binary
        listing = "".join(f"{suite}.\\n  IsRegistered\\n" for suite in suites)
        path.write_text("#!/bin/sh\nprintf '%b' '" + listing + "'\n")
        path.chmod(0o755)

    def run_checker(self, root: Path) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["python3", str(root / "scripts" / CHECKER.name)],
            cwd=root,
            text=True,
            capture_output=True,
        )

    def test_browser_suite_cannot_be_covered_by_the_unit_binary_filter(self) -> None:
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        (root / "scripts").mkdir()
        (root / "tangent-chromium" / "browser").mkdir(parents=True)
        (root / "chromium" / "src" / "out" / "Tangent").mkdir(parents=True)
        shutil.copy2(CHECKER, root / "scripts" / CHECKER.name)
        # Not a git checkout, so the tree resolves to the fixture's chromium/.
        (root / "scripts" / "lib").mkdir()
        shutil.copy2(TREE_LIB, root / "scripts" / "lib" / TREE_LIB.name)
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
        self.write_fake_gtest(root, "unit_tests", ())
        self.write_fake_gtest(root, "tangent_browser_tests", ("FooTangentBar",))

        result = self.run_checker(root)

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("runner never", result.stderr)

    def test_source_suite_missing_from_built_binary_is_rejected(self) -> None:
        root = self.make_fixture(unit_suites=("SomeOtherTangentTest",))

        result = self.run_checker(root)

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("FooTangentTest", result.stderr)
        self.assertIn("not registered", result.stderr)

    def test_missing_built_binary_is_rejected_cleanly(self) -> None:
        root = self.make_fixture(unit_suites=("FooTangentTest",))
        (
            root
            / "chromium"
            / "src"
            / "out"
            / "Tangent"
            / "tangent_browser_tests"
        ).unlink()

        result = self.run_checker(root)

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("built test binary is missing", result.stderr)
        self.assertNotIn("Traceback", result.stderr)

    def test_source_suite_present_in_built_binary_and_filter_passes(self) -> None:
        root = self.make_fixture(unit_suites=("FooTangentTest",))

        result = self.run_checker(root)

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def write_browser_runs(self, root: Path, *lines: str) -> None:
        (root / "scripts" / "test-all.sh").write_text(
            "\n".join(["out/unit_tests --gtest_filter='Nothing*'", *lines])
        )
        (
            root / "tangent-chromium" / "browser" / "foo_tangent_unittest.cc"
        ).unlink()
        (
            root / "tangent-chromium" / "browser" / "slow_browsertest.cc"
        ).write_text("IN_PROC_BROWSER_TEST_F(SlowFrameTest, Holds) {}")
        self.write_fake_gtest(root, "tangent_browser_tests", ("SlowFrameTest",))

    def test_a_suite_selected_by_a_later_serial_run_through_a_variable_passes(
        self,
    ) -> None:
        root = self.make_fixture()
        self.write_browser_runs(
            root,
            "SERIAL='SlowFrameTest.*'",
            'out/tangent_browser_tests --gtest_filter="Tangent*:-$SERIAL"',
            'out/tangent_browser_tests --gtest_filter="$SERIAL"',
        )

        result = self.run_checker(root)

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_a_filter_naming_an_unassigned_variable_is_rejected(self) -> None:
        root = self.make_fixture()
        self.write_browser_runs(
            root,
            'out/tangent_browser_tests --gtest_filter="Tangent*:-$SERIAL"',
            'out/tangent_browser_tests --gtest_filter="$SERIAL"',
        )

        result = self.run_checker(root)

        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("not a single-quoted assignment", result.stderr)
        self.assertNotIn("Traceback", result.stderr)


if __name__ == "__main__":
    unittest.main()
