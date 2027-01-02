#!/usr/bin/env python3
"""Tests for share-cores.py: who gets cores, and when they come back."""
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
import time
import unittest

TOOL = Path(__file__).with_name("share-cores.py")
# Notes when it starts and ends, so a test can see what ran together.
NOTE = "import sys,time; f=open(sys.argv[1],'a',buffering=1); f.write('+\\n'); time.sleep(0.4); f.write('-\\n')"


class ShareCoresTest(unittest.TestCase):
    def setUp(self) -> None:
        self.scratch = tempfile.TemporaryDirectory()
        self.addCleanup(self.scratch.cleanup)
        self.log = Path(self.scratch.name, "log")
        self.env = {k: v for k, v in os.environ.items()
                    if k not in ("TANGENT_CORES", "CARGO_BUILD_JOBS", "RUST_TEST_THREADS", "JOBS")}
        self.env.update(TANGENT_CORES_DIR=str(Path(self.scratch.name, "cores")), TANGENT_SHARED_CORES="4")

    def start(self, *args: str, **more) -> subprocess.Popen:
        return subprocess.Popen([sys.executable, str(TOOL), *args], env=self.env, text=True,
                                stdout=subprocess.PIPE, stderr=subprocess.PIPE, **more)

    def together(self, cores: str, count: int) -> int:
        """How many of `count` commands ran at the same time."""
        runs = [self.start("-n", cores, sys.executable, "-c", NOTE, str(self.log)) for _ in range(count)]
        for run in runs:
            self.assertEqual(run.communicate(timeout=60)[1].count("Traceback"), 0)
            self.assertEqual(run.returncode, 0)
        now = most = 0
        for line in self.log.read_text().split():
            now += 1 if line == "+" else -1
            most = max(most, now)
        return most

    def test_commands_run_together_only_while_there_are_cores(self) -> None:
        self.assertLessEqual(self.together("2", 5), 2)

    def test_a_command_that_needs_every_core_runs_alone(self) -> None:
        # Nine of four is four: it waits for all of them, not for ever.
        self.assertEqual(self.together("9", 3), 1)

    def test_the_command_learns_its_share_and_the_caller_can_overrule_it(self) -> None:
        self.env["JOBS"] = "1"
        out, _ = self.start("-n", "3", "sh", "-c", "echo $CARGO_BUILD_JOBS $RUST_TEST_THREADS $JOBS").communicate(timeout=60)
        self.assertEqual(out, "3 3 1\n")

    def test_a_command_inside_another_uses_the_same_cores(self) -> None:
        out, _ = self.start("-n", "4", sys.executable, str(TOOL), "-n", "4", "echo", "inside").communicate(timeout=60)
        self.assertEqual(out, "inside\n")

    def test_the_exit_status_is_the_commands(self) -> None:
        for command, status in (("exit 7", 7), ("kill -TERM $$", 128 + signal.SIGTERM)):
            run = self.start("sh", "-c", command)
            run.communicate(timeout=60)
            self.assertEqual(run.returncode, status)

    def test_a_killed_command_and_a_daemon_left_behind_give_their_cores_back(self) -> None:
        started = time.monotonic()
        self.start("-n", "4", "sh", "-c", "sleep 25 >/dev/null 2>&1 & exit 0").communicate(timeout=60)
        killed = self.start("-n", "4", "sh", "-c", "echo up; exec sleep 60")
        self.assertEqual(killed.stdout.readline(), "up\n")
        killed.terminate()
        killed.communicate(timeout=60)
        after = self.start("-n", "4", "true")
        after.communicate(timeout=60)
        self.assertEqual(after.returncode, 0)
        self.assertLess(time.monotonic() - started, 20)


if __name__ == "__main__":
    unittest.main()
