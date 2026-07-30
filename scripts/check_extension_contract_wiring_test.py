#!/usr/bin/env python3

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


CHECKER = Path(__file__).with_name("check-extension-contract-wiring.py")


class ExtensionContractWiringTest(unittest.TestCase):
    def make_fixture(self) -> Path:
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        (root / "scripts").mkdir()
        (root / "tangent-chromium" / "patches").mkdir(parents=True)
        (root / "tangent-chromium" / "browser" / "extensions").mkdir(
            parents=True
        )
        shutil.copy2(CHECKER, root / "scripts" / CHECKER.name)
        (root / "tangent-chromium" / "patches" / "apply-wiring.py").write_text(
            "# no stock call sites\n"
        )
        # Definitions are deliberately present: a wiring checker must prove
        # stock call sites, not confuse unused gateway implementations for use.
        (
            root
            / "tangent-chromium/browser/extensions/extension_api_adapter.cc"
        ).write_text(
            "\n".join(
                [
                    "ShouldRejectWindowCreate",
                    "ShouldRejectWindowUpdate",
                    "ShouldRejectWindowRemove",
                    "requested_window_id",
                    "PreflightLogicalTabMoves",
                    "CatalogSnapshot().spaces",
                    "MaterializeLogicalWindow",
                ]
            )
        )
        return root

    def test_gateway_definitions_without_stock_callsites_fail(self) -> None:
        root = self.make_fixture()
        result = subprocess.run(
            ["python3", str(root / "scripts" / CHECKER.name)],
            cwd=root,
            text=True,
            capture_output=True,
        )
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_windows_remove_definition_without_callsite_fails(self) -> None:
        root = self.make_fixture()
        wiring = (
            root / "tangent-chromium" / "patches" / "apply-wiring.py"
        )
        wiring.write_text(
            "\n".join(
                [
                    "ShouldRejectWindowCreate",
                    "ShouldRejectWindowUpdate",
                    "MoveWithinLogicalWindow",
                    "PreflightLogicalTabMoves",
                    "CreateAllWindowValues",
                    "MaterializeLogicalWindow",
                ]
            )
        )
        result = subprocess.run(
            ["python3", str(root / "scripts" / CHECKER.name)],
            cwd=root,
            text=True,
            capture_output=True,
        )
        self.assertNotEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_all_gateway_names_as_sentinels_without_callsites_fail(self) -> None:
        root = self.make_fixture()
        wiring = root / "tangent-chromium" / "patches" / "apply-wiring.py"
        wiring.write_text(
            "\n".join(
                [
                    'sentinel = "ShouldRejectWindowCreate"',
                    'sentinel = "ShouldRejectWindowUpdate"',
                    'sentinel = "ShouldRejectWindowRemove"',
                    'sentinel = "MoveWithinLogicalWindow"',
                    'sentinel = "PreflightLogicalTabMoves"',
                    'sentinel = "CreateAllWindowValues"',
                    'sentinel = "MaterializeLogicalWindow"',
                ]
            )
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
