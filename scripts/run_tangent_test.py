#!/usr/bin/env python3
"""Exercise the real dev launcher with a temporary checkout and a fake macOS open."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest

SCRIPTS = Path(__file__).resolve().parent


class DevLaunchTest(unittest.TestCase):
    def setUp(self):
        temp = tempfile.TemporaryDirectory(prefix="Tangent launch ")
        self.addCleanup(temp.cleanup)
        self.root = Path(temp.name).resolve()
        self.src = self.root / "chromium/src"
        self.out = self.src / "out/Tangent"
        self.bundle = self.out / "Tangent.app"
        binary = self.bundle / "Contents/MacOS/Tangent"
        binary.parent.mkdir(parents=True)
        binary.touch()  # executing the app directly must fail
        (self.root / "tangent-chromium").mkdir()
        (self.src / "tangent").symlink_to(self.root / "tangent-chromium")
        self.dylib = self.root / "tangent-ui/target/release/libtangent_ui.dylib"
        self.dylib.parent.mkdir(parents=True)
        self.dylib.touch()
        scripts = self.root / "scripts"
        (scripts / "lib").mkdir(parents=True)
        for name in ("chromium-tree.sh", "chromium_tree.py"):
            shutil.copy(SCRIPTS / "lib" / name, scripts / "lib")
        self.launcher = scripts / "run-tangent.sh"
        source = (SCRIPTS / self.launcher.name).read_text()
        self.assertIn("exec /usr/bin/open ", source)
        self.launcher.write_text(source.replace("exec /usr/bin/open ", "exec fake-open "))
        for name, body in (("fake-open", '''printf '%s\\n' "$@"'''),
                           ("pgrep", 'echo "${TEST_PID:-}"')):
            mock = scripts / name
            mock.write_text("#!/bin/bash\n" + body + "\n")
            mock.chmod(0o755)
        self.env = {"PATH": f"{scripts}:{os.environ['PATH']}",
                    "TANGENT_CHROMIUM_DIR": str(self.src.parent)}

    def launch(self, *args):
        return subprocess.run(["/bin/bash", self.launcher, *args], cwd=self.root,
                              env=self.env, text=True, capture_output=True)

    def test_restore_dispatches_exact_bundle_and_profile(self):
        result = self.launch()
        self.assertEqual(result.returncode, 0, result.stderr)
        argv = result.stdout.splitlines()
        self.assertEqual(argv[:5], ["-n", "--stderr", "/tmp/chromium.log",
                                    str(self.bundle), "--args"])
        self.assertIn(f"--user-data-dir={self.root}/.dev-profile", argv[5:])
        self.assertIn(f"--tangent-dylib={self.dylib}", argv[5:])
        self.assertIn("--no-first-run", argv[5:])
        self.assertFalse(any(arg.startswith("--profile-directory=") for arg in argv))
        self.assertNotIn("--tangent-test-input", argv)
        self.assertTrue(all(arg.startswith("--") for arg in argv[5:]))

    def test_url_and_overrides_survive_dispatch(self):
        url = "https://example.org/?x=1&y=2"
        self.env.update(TANGENT_PROFILE_DIR="/tmp/profile with spaces",
                        TANGENT_VLOG="1", TANGENT_TEST_INPUT="1",
                        TANGENT_FIRST_RUN="1")
        result = self.launch(url)
        self.assertEqual(result.returncode, 0, result.stderr)
        argv = result.stdout.splitlines()
        self.assertEqual(argv[-1], url)
        self.assertIn("--user-data-dir=/tmp/profile with spaces", argv)
        self.assertIn("--tangent-test-input", argv)
        self.assertIn("--v=1", argv)
        self.assertNotIn("--no-first-run", argv)

    def test_snapshot_uses_its_own_bundle_and_dylib(self):
        snapshot = self.out.parent / "Tangent-snap-test"
        shutil.copytree(self.out, snapshot)
        dylib = snapshot / "snapshot lib.dylib"
        dylib.touch()
        # Exercise the launcher side of the snapshot contract in isolation.
        # build_snapshot_test.py covers manifest validation and ownership.
        (self.launcher.parent / "lib/build_snapshot.py").write_text(
            "import sys\n"
            f"print({str(snapshot)!r} if sys.argv[1] == 'resolve' "
            f"else {str(dylib)!r})\n")
        result = self.launch("--snapshot", snapshot.name)
        self.assertEqual(result.returncode, 0, result.stderr)
        argv = result.stdout.splitlines()
        self.assertIn(str(snapshot / "Tangent.app"), argv)
        self.assertIn(f"--tangent-dylib={dylib}", argv)
        self.assertNotIn(f"--tangent-dylib={self.dylib}", argv)

    def test_running_build_stops_before_dispatch(self):
        self.env["TEST_PID"] = "1234"
        result = self.launch()
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("already running", result.stderr)
        self.assertEqual(result.stdout, "")


if __name__ == "__main__":
    unittest.main()
