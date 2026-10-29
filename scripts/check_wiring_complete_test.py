#!/usr/bin/env python3

import shutil
import subprocess
import tempfile
import textwrap
import unittest
from pathlib import Path


CHECKER = Path(__file__).with_name("check-wiring-complete.py")
TREE_LIB = Path(__file__).with_name("lib") / "chromium_tree.py"


class WiringCompletenessTest(unittest.TestCase):
    def make_fixture(self) -> Path:
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        (root / "scripts" / "lib").mkdir(parents=True)
        (root / "tangent-chromium" / "patches").mkdir(parents=True)
        shutil.copy2(CHECKER, root / "scripts" / CHECKER.name)
        # The fixture is not a git checkout, so the tree resolves to its own
        # chromium/ rather than a shared one.
        shutil.copy2(TREE_LIB, root / "scripts" / "lib" / TREE_LIB.name)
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

    def test_typescript_wiring_target_is_owned(self) -> None:
        root = self.make_fixture()
        chromium = root / "chromium" / "src"
        target = chromium / "chrome/browser/resources/picker.ts"
        target.parent.mkdir(parents=True)
        target.write_text("upstream ts\n")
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
                "typescript baseline",
            ],
            cwd=chromium,
            check=True,
        )
        wiring = root / "tangent-chromium" / "patches" / "apply-wiring.py"
        wiring.write_text(
            wiring.read_text()
            + textwrap.dedent(
                """\
                path = src / "chrome/browser/resources/picker.ts"
                text = path.read_text()
                path.write_text(text.replace("upstream ts\\n", "wired ts\\n"))
                """
            )
        )
        (chromium / "chrome/browser/ui/browser.cc").write_text("wired\n")
        target.write_text("wired ts\n")

        result = self.run_checker(root)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_missing_checkout_fails(self) -> None:
        root = self.make_fixture()
        shutil.rmtree(root / "chromium")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    # ---- Declared links -------------------------------------------------
    #
    # These paths are EXEMPT from the divergence checks above, which is only
    # sound while each one is exactly the symlink point-chromium-tree.py
    # declares, pointing into the checkout being checked.
    # Exempting by name alone means a link retargeted at an uncommitted tree
    # carries unreviewed code through every gate and into a signed release,
    # under a receipt that names only the clean outer commit.

    def make_linked_fixture(self) -> Path:
        """A fixture that PASSES, so a link test isolates the link."""
        root = self.make_fixture()
        # Apply the wiring locally so the checkout matches a pristine replay.
        target = root / "chromium/src/chrome/browser/ui/browser.cc"
        target.write_text("wired\n")
        (root / "payload").mkdir()
        (root / "scripts" / "point-chromium-tree.py").write_text(
            'TREE_LINKS = {\n    "tangent": "payload",\n}\n'
        )
        (root / "chromium" / "src" / "tangent").symlink_to(
            root.resolve() / "payload")
        result = self.run_checker(root)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return root

    def test_correctly_declared_link_passes(self) -> None:
        # Guards the other two: a gate that rejected every link would "pass"
        # them while making the checker useless.
        self.make_linked_fixture()

    def test_declared_link_retargeted_elsewhere_fails(self) -> None:
        root = self.make_linked_fixture()
        elsewhere = root / "uncommitted"
        elsewhere.mkdir()
        (elsewhere / "evil.cc").write_text("never reviewed\n")
        link = root / "chromium" / "src" / "tangent"
        link.unlink()
        link.symlink_to(elsewhere)
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("tangent", result.stderr)

    def test_tree_serving_another_checkout_fails(self) -> None:
        # The shared tree pointed at a sibling worktree carries that
        # worktree's code: identical declarations, different checkout.
        root = self.make_linked_fixture()
        sibling = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, sibling)
        (sibling / "payload").mkdir()
        link = root / "chromium" / "src" / "tangent"
        link.unlink()
        link.symlink_to(sibling.resolve() / "payload")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn("this checkout needs", result.stderr)

    def test_relative_link_from_before_the_shared_tree_fails(self) -> None:
        # Relative links named "this checkout" only while the tree lived
        # inside it; a worktree build would follow them to the main one.
        root = self.make_linked_fixture()
        link = root / "chromium" / "src" / "tangent"
        link.unlink()
        link.symlink_to("../../payload")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_declared_link_replaced_by_real_directory_fails(self) -> None:
        root = self.make_linked_fixture()
        link = root / "chromium" / "src" / "tangent"
        link.unlink()
        link.mkdir()
        (link / "evil.cc").write_text("never reviewed\n")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)


if __name__ == "__main__":
    unittest.main()
