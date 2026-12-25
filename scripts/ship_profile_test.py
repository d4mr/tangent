#!/usr/bin/env python3
"""An official build ships the "ship" profile's library, and nothing else does."""

from pathlib import Path
import os
import subprocess
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
PACKAGING = ROOT / "tangent-chromium/packaging"


def between(text, start, end):
    return start + text.split(start, 1)[1].split(end, 1)[0] + end


class ShipProfileTest(unittest.TestCase):
    def chosen(self, args):
        # The lines of build-chromium.sh that choose, run against an args.gn.
        block = between((ROOT / "scripts/build-chromium.sh").read_text(),
                        "UI_PROFILE=release\n", "\nfi\n")
        with tempfile.TemporaryDirectory() as src:
            if args is not None:
                Path(src, "args.gn").write_text(args)
            return subprocess.run(
                ["/bin/bash", "-euc", block + 'echo "$UI_PROFILE"'], text=True, check=True,
                stdout=subprocess.PIPE, env={**os.environ, "CHROMIUM_SRC": src, "BUILD_DIR": "."},
            ).stdout.strip()

    def test_only_an_official_build_takes_the_shipping_profile(self):
        release = (ROOT / "scripts/release-args.gn").read_text()
        self.assertEqual(self.chosen(release), "ship")
        self.assertEqual(self.chosen("is_official_build = false\n"), "release")
        self.assertEqual(self.chosen("# is_official_build = true\n"), "release")
        self.assertEqual(self.chosen(None), "release")

    def test_the_bundle_takes_the_same_library(self):
        action = between((ROOT / "tangent-chromium/browser/ui/views/BUILD.gn").read_text(),
                         "if (is_official_build) {", "\n    outputs")
        shipped, _, other = action.partition("} else {")
        self.assertIn('"//tangent/packaging/ship/libtangent_ui.dylib"', shipped)
        self.assertIn('"//tangent/packaging/libtangent_ui.dylib"', other)
        for link, profile in (("ship/libtangent_ui.dylib", "ship"),
                              ("libtangent_ui.dylib", "release")):
            target = os.path.normpath(PACKAGING / Path(link).parent / os.readlink(PACKAGING / link))
            self.assertEqual(target, str(ROOT / f"tangent-ui/target/{profile}/libtangent_ui.dylib"))

    def test_what_ships_keeps_one_codegen_unit(self):
        ship = (ROOT / "tangent-ui/Cargo.toml").read_text().split("[profile.ship]\n", 1)[1]
        settings = ship.split("\n[", 1)[0].splitlines()
        self.assertIn('inherits = "release"', settings)
        self.assertIn('lto = "thin"', settings)
        self.assertIn("codegen-units = 1", settings)

    def test_the_release_checks_the_library_it_ships(self):
        self.assertIn('verify_compiled_settings "$SOURCE_ROOT/tangent-ui/target/ship/deps"',
                      (ROOT / "scripts/package-release.sh").read_text())


if __name__ == "__main__":
    unittest.main()
