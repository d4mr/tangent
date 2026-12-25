#!/usr/bin/env python3

import os
import shutil
import subprocess
import tempfile
from patch_fixture import add_patch
import unittest
from pathlib import Path


CHECKER = Path(__file__).with_name("check-wiring-complete.py")
TREE_LIB = Path(__file__).with_name("lib") / "chromium_tree.py"
# Fixture commits must not need the signing key or hooks of whoever runs this.
os.environ["GIT_CONFIG_GLOBAL"] = os.devnull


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
        shutil.copy2(TREE_LIB.with_name("patches.py"), root / "scripts/lib")
        add_patch(root, "chrome/browser/ui/browser.cc", "upstream", "wired")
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

    def test_unlisted_autofill_bubble_fails_replay(self) -> None:
        root = self.make_fixture()
        src = root / "chromium/src"
        header = src / "chrome/browser/ui/autofill/autofill_bubble_handler.h"
        header.parent.mkdir()
        header.write_text("virtual AutofillBubbleBase* ShowNewOffer();\n")
        subprocess.run(["git", "add", str(header)], cwd=src, check=True)
        subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.com",
                        "commit", "-qm", "upstream offer"], cwd=src, check=True)
        inventory = root / "docs/surfaces.md"
        inventory.parent.mkdir()
        inventory.write_text("| Old | Owned | `ShowOldOffer` |\n")
        cmd = ["python3", str(root / "scripts" / CHECKER.name), "--replay-only"]
        result = subprocess.run(cmd, cwd=root, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("ShowNewOffer", result.stderr)
        inventory.write_text("| New | Stock, pane | `ShowNewOffer` |\n")
        subprocess.run(cmd, cwd=root, check=True)

    def test_new_pair_assertion_in_shared_split_path_fails(self) -> None:
        root = self.make_fixture()
        src = root / "chromium/src"
        stock = src / "chrome/browser/ui/tabs/split_tab_util.cc"
        stock.parent.mkdir(parents=True)
        stock.write_text("void RestoreSplit() {\n  CHECK_EQ(\n    tabs.size(), 2u);\n}\n")
        subprocess.run(["git", "add", str(stock)], cwd=src, check=True)
        subprocess.run(["git", "-c", "user.name=Test", "-c", "user.email=test@example.com",
                        "commit", "-qm", "upstream split change"], cwd=src, check=True)
        (src / "chrome/browser/ui/browser.cc").write_text("wired\n")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("split_tab_util.cc:2 assumes a split", result.stderr)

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
        add_patch(root, "chrome/browser/resources/picker.ts", "upstream ts", "wired ts")
        (chromium / "chrome/browser/ui/browser.cc").write_text("wired\n")
        target.write_text("wired ts\n")

        result = self.run_checker(root)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_missing_checkout_fails(self) -> None:
        root = self.make_fixture()
        shutil.rmtree(root / "chromium")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    # ---- Nested repositories --------------------------------------------
    #
    # Chromium carries DEPS such as devtools-frontend as gitlinks, and the
    # tree sets diff.ignoreSubmodules=dirty: chromium/src's git holds none of
    # their files at HEAD and reports no edit inside them. Each wired file
    # must be read from, and checked against, its own repository.

    NESTED = "third_party/devtools-frontend/src"
    FRONTEND = "front_end/panels/emulation/AdvancedApp.ts"

    def make_nested_fixture(self) -> Path:
        """A fixture that PASSES with one wired file in a nested repo."""
        root = self.make_fixture()
        chromium = root / "chromium" / "src"
        nested = chromium / self.NESTED
        target = nested / self.FRONTEND
        target.parent.mkdir(parents=True)
        target.write_text("upstream frontend\n")
        commit = ["git", "-c", "user.name=Tangent Test",
                  "-c", "user.email=test@example.invalid", "commit", "-qm"]
        subprocess.run(["git", "init", "-q"], cwd=nested, check=True)
        subprocess.run(["git", "add", "."], cwd=nested, check=True)
        subprocess.run([*commit, "frontend"], cwd=nested, check=True)
        # As in a gclient checkout: a gitlink, with edits inside it hidden.
        subprocess.run(["git", "add", self.NESTED], cwd=chromium, check=True,
                       capture_output=True)
        subprocess.run([*commit, "gitlink"], cwd=chromium, check=True)
        subprocess.run(["git", "config", "diff.ignoreSubmodules", "dirty"],
                       cwd=chromium, check=True)
        add_patch(root, f"{self.NESTED}/{self.FRONTEND}", "upstream frontend", "wired frontend")
        (chromium / "chrome/browser/ui/browser.cc").write_text("wired\n")
        target.write_text("wired frontend\n")
        result = self.run_checker(root)
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        return root

    def test_preflight_and_backup_before_repin(self):
        root = self.make_nested_fixture()
        src = root / "chromium/src"
        (src / "tangent").symlink_to(root / "tangent-chromium")
        lock = root / "build.lock"
        command = ["lockf", str(lock), "python3", CHECKER.with_name("point-chromium-tree.py"),
                   "--prepare-repin", "156.0.0.0"]
        env = dict(os.environ, TANGENT_CHROMIUM_DIR=str(src.parent), TANGENT_BUILD_LOCK=str(lock))
        extra = src / self.NESTED / "extra"
        extra.write_text("local work")
        refused = subprocess.run(command, env=env, capture_output=True, text=True)
        self.assertIn("unowned stock changes", refused.stderr)
        self.assertEqual((src / "chrome/browser/ui/browser.cc").read_text(), "wired\n")
        extra.unlink()
        subprocess.run(command, env=env, check=True)
        self.assertEqual((src / "chrome/browser/ui/browser.cc").read_text(), "upstream\n")
        self.assertEqual((src / self.NESTED / self.FRONTEND).read_text(), "upstream frontend\n")
        backup, = src.parent.glob("prepin-*.diff")
        subprocess.run(["git", "apply", "--no-index", backup], cwd=src, check=True)
        self.assertEqual(self.run_checker(root).returncode, 0)

    def test_correct_nested_wiring_passes(self) -> None:
        # Guards the rest: a checker that refused every nested file would
        # "pass" them while making nested wiring impossible.
        self.make_nested_fixture()

    def test_missing_nested_edit_fails(self) -> None:
        root = self.make_nested_fixture()
        target = root / "chromium/src" / self.NESTED / self.FRONTEND
        target.write_text("upstream frontend\n")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(self.FRONTEND, result.stdout + result.stderr)

    def test_uncaptured_nested_edit_fails(self) -> None:
        root = self.make_nested_fixture()
        target = root / "chromium/src" / self.NESTED / self.FRONTEND
        target.write_text("wired frontend\nuncaptured\n")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_untracked_file_in_nested_repo_fails(self) -> None:
        root = self.make_nested_fixture()
        stray = root / "chromium/src" / self.NESTED / "front_end/stray.ts"
        stray.write_text("not reproducible\n")
        result = self.run_checker(root)
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertIn(f"{self.NESTED}/front_end/stray.ts",
                      result.stdout + result.stderr)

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
