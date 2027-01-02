#!/usr/bin/env python3
"""lib/side_by_side.py runs every check and never hides a failure."""

from pathlib import Path
import os
import subprocess
import sys
import tempfile
import unittest

RUNNER = Path(__file__).resolve().parent / "lib/side_by_side.py"


def together(*commands, jobs="4"):
    done = subprocess.run([sys.executable, RUNNER], input="\n".join(commands), text=True,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT, timeout=60,
                          env={**os.environ, "TANGENT_CHECK_JOBS": jobs})
    return done.returncode, done.stdout


class SideBySideTest(unittest.TestCase):
    def test_all_pass(self):
        code, out = together("echo one", "echo two >&2")
        self.assertEqual(code, 0, out)
        self.assertIn("one", out)
        self.assertIn("two", out)
        self.assertIn("2 checks passed.", out)

    def test_every_failure_is_named_and_the_rest_still_runs(self):
        with tempfile.TemporaryDirectory() as scratch:
            code, out = together("echo why; exit 3", "kill -9 $$", f"touch '{scratch}/ran'", jobs="1")
            self.assertTrue(Path(scratch, "ran").exists())
        self.assertNotEqual(code, 0)
        self.assertIn("why", out)
        self.assertIn("echo why; exit 3 (exit 3)", out)
        self.assertIn("kill -9 $$ (exit -9)", out)

    def test_they_overlap(self):
        # Each waits for the other, so one after the other would never end.
        with tempfile.TemporaryDirectory() as d:
            wait = "touch {0}/{1}; for _ in $(seq 100); do [ -e {0}/{2} ] && exit 0; sleep 0.1; done; exit 1"
            code, out = together(wait.format(d, "a", "b"), wait.format(d, "b", "a"), jobs="2")
        self.assertEqual(code, 0, out)

    def test_an_empty_list_is_an_error(self):
        self.assertNotEqual(together()[0], 0)


if __name__ == "__main__":
    unittest.main()
