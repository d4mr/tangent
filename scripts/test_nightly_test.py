#!/usr/bin/env python3
"""test-nightly.sh with stand-ins for the build and the tests."""

import os
import shutil
import signal
import subprocess
import tempfile
import time
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent

# Writes its name down, then passes, fails or hangs as the file of that name says.
STEP = """#!/bin/bash
step="$1"
echo "$step" >>"$RAN"
case "$(cat "$TANGENT_STEPS/$step" 2>/dev/null)" in
  fail) echo "$step says why"; exit 7 ;;
  hang) sleep 300 & echo $! >"$TANGENT_STEPS/$step.pid"; wait ;;
esac
"""


class NightlyGateTest(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp(prefix="tangent-nightly-")).resolve()
        self.addCleanup(shutil.rmtree, self.root, True)
        self.steps = self.root / "steps"
        self.steps.mkdir()
        self.snapshot = self.root / "snapshot"
        self.ran = self.root / "ran"
        self.env = {**os.environ, "RAN": str(self.ran), "TANGENT_STEPS": str(self.steps),
                    "SNAP": str(self.snapshot), "TANGENT_GATE_BUILT": str(self.root / "built")}
        shutil.copy(SCRIPTS / "test-nightly.sh", self.script("scripts/test-nightly.sh"))
        self.write("scripts/step", STEP)
        self.write("scripts/lib/build_snapshot.py",
                   "import os\nprint(os.environ['SNAP'] if os.path.exists(os.environ['SNAP']) else '')\n")
        self.write("scripts/build-chromium.sh",
                   '#!/bin/bash\nset -e\n"$(dirname "$0")/step" build\nmkdir -p "$SNAP/tangent-snapshot"\n'
                   'echo "$SNAP" >"$TANGENT_SNAPSHOT_FILE"\n')
        self.write("sync/check.sh", '#!/bin/bash\nexec "$(dirname "$0")/../scripts/step" sync\n')
        self.write("scripts/test-snapshot.sh", '#!/bin/bash\nexec "$(dirname "$0")/step" native-sync\n')
        self.write("scripts/test-presentation-contracts.sh",
                   '#!/bin/bash\nexec "$(dirname "$0")/step" "$2"\n')

    def script(self, name: str) -> Path:
        path = self.root / name
        path.parent.mkdir(parents=True, exist_ok=True)
        return path

    def write(self, name: str, text: str) -> None:
        path = self.script(name)
        path.write_text(text)
        path.chmod(0o755)

    def gate(self) -> tuple[int, list[str], str]:
        self.ran.write_text("")
        done = subprocess.run([self.root / "scripts/test-nightly.sh"], env=self.env,
                              capture_output=True, text=True, timeout=60)
        return done.returncode, sorted(self.ran.read_text().split()), done.stdout + done.stderr

    def gone(self, step: str) -> bool:
        pid = int((self.steps / f"{step}.pid").read_text())
        for _ in range(50):
            try:
                os.kill(pid, 0)
            except ProcessLookupError:
                return True
            time.sleep(0.1)
        return False

    def test_what_passed_does_not_run_again(self) -> None:
        code, ran, out = self.gate()
        self.assertEqual((code, ran), (0, ["build", "native-sync", "rare", "routing", "sync"]), out)
        self.assertTrue((self.root / "built").exists())
        self.assertEqual(self.gate()[:2], (0, []))
        # Another build has passed nothing.
        shutil.rmtree(self.snapshot)
        self.assertEqual(self.gate()[1], ["build", "native-sync", "rare", "routing", "sync"])

    def test_the_first_failure_ends_the_rest_and_only_the_missing_runs_again(self) -> None:
        (self.steps / "sync").write_text("fail")
        (self.steps / "rare").write_text("hang")
        # The failure comes once the browsers are at work.
        self.write("sync/check.sh", '#!/bin/bash\nwhile [ ! -s "$TANGENT_STEPS/rare.pid" ]; do sleep 0.1; done\n'
                   'exec "$(dirname "$0")/../scripts/step" sync\n')
        started = time.monotonic()
        code, _, out = self.gate()
        self.assertNotEqual(code, 0)
        self.assertLess(time.monotonic() - started, 30)
        self.assertIn("sync says why", out)
        self.assertTrue(self.gone("rare"))
        (self.steps / "sync").unlink()
        (self.steps / "rare").unlink()
        self.assertEqual(self.gate()[:2], (0, ["rare", "sync"]))

    def test_a_failed_build_starts_nothing(self) -> None:
        (self.steps / "build").write_text("fail")
        code, ran, _ = self.gate()
        self.assertNotEqual(code, 0)
        self.assertEqual(ran, ["build"])
        self.assertFalse((self.root / "built").exists())

    def test_stopping_it_stops_the_tests(self) -> None:
        (self.steps / "rare").write_text("hang")
        self.ran.write_text("")
        with subprocess.Popen([self.root / "scripts/test-nightly.sh"], env=self.env,
                              stdout=subprocess.DEVNULL, start_new_session=True) as gate:
            while not (self.steps / "rare.pid").exists() or not (self.steps / "rare.pid").read_text():
                time.sleep(0.1)
            os.killpg(gate.pid, signal.SIGTERM)
            self.assertNotEqual(gate.wait(timeout=20), 0)
        self.assertTrue(self.gone("rare"))


if __name__ == "__main__":
    unittest.main()
