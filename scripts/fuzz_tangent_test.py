#!/usr/bin/env python3
"""Tests for fuzz-tangent.py's app identity and palette-opened oracle."""

from pathlib import Path
import importlib.util
import re
import unittest


ROOT = Path(__file__).resolve().parents[1]
SPEC = importlib.util.spec_from_file_location(
    "fuzz_tangent", ROOT / "scripts" / "fuzz-tangent.py")
fuzz = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(fuzz)


def gate_line(enabled, palette):
    """frame.rs's gate-flip line, rendered from its own format string."""
    source = (ROOT / "tangent-ui" / "src" / "frame.rs").read_text()
    fmt = re.search(r'"(drag zones gate -> \{\}:[^"]*)"', source, re.S)
    template = re.sub(r"\\\n\s*", "", fmt.group(1))
    values = ["false"] * template.count("{}")
    values[0] = str(enabled).lower()
    names = re.findall(r"(\w+)=\{\}", template)
    values[1 + names.index("palette")] = str(palette).lower()
    return template.replace("{}", "%s") % tuple(values)


class PaletteOracleTest(unittest.TestCase):
    def test_palette_opening_is_seen(self):
        self.assertTrue(fuzz.palette_gate_closed(
            ["noise", gate_line(enabled=False, palette=True)]))

    def test_gate_closed_by_another_term_is_not_the_palette(self):
        self.assertFalse(fuzz.palette_gate_closed(
            [gate_line(enabled=False, palette=False)]))

    def test_no_flip_is_not_an_open(self):
        self.assertFalse(fuzz.palette_gate_closed(
            [gate_line(enabled=True, palette=False)]))

    def test_open_goes_through_new_tab_command(self):
        self.assertEqual(
            fuzz.PALETTE_OPEN,
            'event {"type":"browser_command","command":34014}')


class AppIdentityTest(unittest.TestCase):
    def test_pattern_matches_the_launched_bundle(self):
        launcher = (ROOT / "scripts" / "run-tangent.sh").read_text()
        self.assertIn('APP="$OUT_DIR/Tangent.app/Contents/MacOS/Tangent"',
                      launcher)
        command = ("/Users/me/chromium/src/out/Tangent/Tangent.app/Contents/"
                   "MacOS/Tangent --user-data-dir=/tmp/p --tangent-test-input")
        self.assertRegex(command, fuzz.APP_PATTERN)

    def test_pattern_skips_helpers(self):
        helper = ("/Users/me/chromium/src/out/Tangent/Tangent.app/Contents/"
                  "Frameworks/Tangent Helper (Renderer).app/Contents/MacOS/"
                  "Tangent Helper (Renderer) --type=renderer")
        self.assertNotRegex(helper, fuzz.APP_PATTERN)


if __name__ == "__main__":
    unittest.main()
