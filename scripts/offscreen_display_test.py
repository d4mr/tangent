#!/usr/bin/env python3
"""Exercise the browser display launcher without changing anyone's displays."""

import json
from pathlib import Path
import subprocess
import sys
import tempfile
import unittest
from unittest.mock import patch

sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
import offscreen_display as display  # noqa: E402


class OffscreenDisplayTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory()
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name)
        self.state = self.root / "secant-vdisplay.json"
        self.state.write_text(json.dumps({"pid": 42, "display": 7}))
        self.vdisplay = subprocess.CompletedProcess([], 0, "/bin/vdisplay\n")
        self.helper = self.root / "target/vdisplay"
        source = self.root / "tools/vdisplay/vdisplay.m"
        for path in (source, self.helper):
            path.parent.mkdir(parents=True)
            path.touch()

    @patch("offscreen_display.subprocess.run")
    def test_reuse_never_toggles_a_live_monitor(self, run):
        run.return_value = self.vdisplay
        self.assertEqual(display.ensure_display(self.root, self.state), 7)
        run.assert_called_once()
        self.assertEqual(run.call_args.args[0][:3], ["/bin/ps", "-p", "42"])

    @patch("offscreen_display.time.sleep")
    @patch("offscreen_display.subprocess.run")
    def test_stale_pid_starts_shared_helper_and_waits_for_new_id(self, run, sleep):
        def respond(command, **kwargs):
            if command[0] == "/bin/launchctl":
                self.assertEqual(self.state.read_text(), "")
                self.assertEqual(command[-3:], [self.helper, "--hz", "120"])
                self.state.write_text(json.dumps({"pid": 99, "display": 8}))
            if command[2] == "42":
                return subprocess.CompletedProcess([], 0, "/bin/something_else\n")
            return self.vdisplay
        run.side_effect = respond
        self.assertEqual(display.ensure_display(self.root, self.state), 8)
        sleep.assert_called_once()

    @patch("offscreen_display.time.sleep")
    @patch("offscreen_display.subprocess.run")
    def test_incomplete_state_never_falls_back_to_desktop(self, run, sleep):
        self.state.write_text("{")
        with self.assertRaisesRegex(RuntimeError, "unavailable"):
            display.ensure_display(self.root, self.state)

    @patch("offscreen_display.shared_chromium_dir")
    def test_build_cache_can_live_apart_from_the_source_pair(self, shared):
        shared.return_value = self.root / "cache/browser/chromium"
        checkout = self.root / "source/tangent-browser"
        self.assertEqual(display.display_source(checkout), self.root / "cache/secant")
        sibling = checkout.parent / "secant"
        build = sibling / "tools/vdisplay/build.sh"
        build.parent.mkdir(parents=True)
        build.touch()
        self.assertEqual(display.display_source(checkout), sibling)

    def test_old_binary_cannot_ignore_display(self):
        self.helper.write_bytes(b"old test executable")
        with self.assertRaisesRegex(RuntimeError, "Rebuild"):
            display.require_guard(self.helper)
        self.helper.write_bytes(b"BrowserWindowsRespectDisplayMode")
        display.require_guard(self.helper)


if __name__ == "__main__":
    unittest.main()
