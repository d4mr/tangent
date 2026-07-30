#!/usr/bin/env python3

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


CHECKER = Path(__file__).with_name("check-extension-contract-wiring.py")


class ExtensionContractWiringTest(unittest.TestCase):
    GATEWAYS = [
        "ShouldRejectWindowCreate",
        "ShouldRejectWindowUpdate",
        "ShouldRejectWindowRemove",
        "MoveWithinLogicalWindow",
        "PreflightLogicalTabMoves",
        "CreateAllWindowValues",
        "MaterializeLogicalWindow",
    ]

    @staticmethod
    def edits_source(
        replacements: list[str], sentinels: list[str] | None = None
    ) -> str:
        if sentinels is None:
            sentinels = ["installed"] * len(replacements)
        edits = [
            ("stock.cc", f"old-{index}", replacement, sentinel)
            for index, (replacement, sentinel) in enumerate(
                zip(replacements, sentinels, strict=True)
            )
        ]
        return f"EDITS = {edits!r}\n"

    def assert_contract_failure(
        self, result: subprocess.CompletedProcess[str], expected: str
    ) -> None:
        output = result.stdout + result.stderr
        self.assertNotEqual(result.returncode, 0, output)
        self.assertNotIn("cannot parse literal EDITS", output)
        self.assertIn("extension contract wiring is incomplete", output)
        self.assertIn(expected, output)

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
            "EDITS = []\n"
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
        self.assert_contract_failure(result, "windows.create rejection")

    def test_windows_remove_definition_without_callsite_fails(self) -> None:
        root = self.make_fixture()
        wiring = (
            root / "tangent-chromium" / "patches" / "apply-wiring.py"
        )
        wiring.write_text(
            self.edits_source(
                [
                    f"tangent::TangentExtensionApi::{gateway}();"
                    for gateway in self.GATEWAYS
                    if gateway != "ShouldRejectWindowRemove"
                ]
            )
        )
        result = subprocess.run(
            ["python3", str(root / "scripts" / CHECKER.name)],
            cwd=root,
            text=True,
            capture_output=True,
        )
        self.assert_contract_failure(result, "windows.remove rejection")

    def test_all_gateway_names_as_sentinels_without_callsites_fail(self) -> None:
        root = self.make_fixture()
        wiring = root / "tangent-chromium" / "patches" / "apply-wiring.py"
        wiring.write_text(
            self.edits_source(
                ["stock code without a Tangent call"] * len(self.GATEWAYS),
                [
                    f"tangent::TangentExtensionApi::{gateway}("
                    for gateway in self.GATEWAYS
                ],
            )
        )
        result = subprocess.run(
            ["python3", str(root / "scripts" / CHECKER.name)],
            cwd=root,
            text=True,
            capture_output=True,
        )
        self.assert_contract_failure(result, "tabs.move destination routing")


if __name__ == "__main__":
    unittest.main()
