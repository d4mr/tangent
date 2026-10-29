#!/usr/bin/env python3

import importlib.util
import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


CHECKER = Path(__file__).with_name("check-extension-contract-wiring.py")
WIRING = Path(__file__).resolve().parents[1] / (
    "tangent-chromium/patches/apply-wiring.py"
)
_spec = importlib.util.spec_from_file_location("checker", CHECKER)
checker = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(checker)
# A stock TabListInterface with exactly the methods the checker knows.
INTERFACE = "class TabListInterface {\n" + "".join(
    f"  virtual void {name}() = 0;\n" for name in checker.TAB_LIST_METHODS
) + "};\n"


class ExtensionContractWiringTest(unittest.TestCase):
    def scratch(self) -> Path:
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        return root

    def fake_chromium(self, files: dict[str, str]) -> Path:
        """A git checkout whose HEAD holds `files` (the stock sources) and,
        unless `files` replaces it, the known TabListInterface."""
        src = self.scratch() / "src"
        (src / "chrome").mkdir(parents=True)
        for path, text in {checker.TAB_LIST_INTERFACE: INTERFACE,
                           **files}.items():
            (src / path).parent.mkdir(parents=True, exist_ok=True)
            (src / path).write_text(text)
        for command in (
            ["git", "init", "-q"],
            ["git", "add", "-A"],
            ["git", "-c", "user.name=t", "-c", "user.email=t@t",
             "commit", "-q", "--allow-empty", "-m", "stock"],
        ):
            subprocess.run(command, cwd=src, check=True)
        return src

    def wiring_without(self, needle: str) -> Path:
        """The tracked wiring with the one EDITS tuple containing `needle`
        removed."""
        source = WIRING.read_text()
        at = source.index(needle)
        start = source.rindex("    (\n", 0, at)
        end = source.index("    ),\n", at) + len("    ),\n")
        path = self.scratch() / "apply-wiring.py"
        path.write_text(source[:start] + source[end:])
        return path

    def check(self, *args: str) -> subprocess.CompletedProcess[str]:
        return subprocess.run(
            ["python3", str(CHECKER), *args], text=True, capture_output=True
        )

    def test_self_test_passes(self) -> None:
        result = self.check("--self-test")
        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)

    def test_missing_checkout_fails(self) -> None:
        result = self.check("--chromium-src", str(self.scratch() / "absent"))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("no Chromium checkout", result.stdout)

    def test_deleted_gateway_install_fails(self) -> None:
        wiring = self.wiring_without(
            "std::make_unique<tangent::TangentTabListGateway>("
        )
        result = self.check(
            "--wiring", str(wiring),
            "--chromium-src", str(self.fake_chromium({})),
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("tab-list gateway install:", result.stdout)

    def test_deleted_refusal_response_fails(self) -> None:
        wiring = self.wiring_without("  if (embedder_refusal_) {")
        result = self.check(
            "--wiring", str(wiring),
            "--chromium-src", str(self.fake_chromium({})),
        )
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("refusal reaches the extension (respond):", result.stdout)

    def test_unclassified_stock_site_fails(self) -> None:
        src = self.fake_chromium(
            {
                "chrome/browser/extensions/api/new_api.cc":
                    "void F() {\n  Navigate(&params);\n}\n",
                "chrome/browser/extensions/api/new_apitest.cc":
                    "  Navigate(&params);\n",
            }
        )
        result = self.check("--chromium-src", str(src))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(
            "chrome/browser/extensions/api/new_api.cc: 1 `Navigate`",
            result.stdout,
        )
        self.assertNotIn("new_apitest.cc", result.stdout)

    def test_new_tab_list_method_fails(self) -> None:
        # An upstream TabListInterface method with a default body compiles
        # without the gateway overriding it, so the bridge's stock body would
        # mutate the hidden host unclassified.
        grown = INTERFACE.replace(
            "};", "  virtual void ReorderEverything(int to) {}\n};")
        result = self.check("--chromium-src", str(self.fake_chromium(
            {checker.TAB_LIST_INTERFACE: grown})))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("TabListInterface::ReorderEverything is new",
                      result.stdout)

    def test_missing_tab_list_interface_fails(self) -> None:
        src = self.fake_chromium({})
        (src / checker.TAB_LIST_INTERFACE).unlink()
        subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t",
                        "commit", "-qam", "drop"], cwd=src, check=True)
        result = self.check("--chromium-src", str(src))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("cannot read", result.stdout)


if __name__ == "__main__":
    unittest.main()
