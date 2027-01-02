#!/usr/bin/env python3
"""Regression test for the shared Rust-build live-dylib safety gate."""

import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import unittest


BUILD_UI = Path(__file__).with_name("build-ui.sh")


class BuildUiLiveDylibGuardTest(unittest.TestCase):
    def test_mapped_release_dylib_refuses_build_before_cargo(self) -> None:
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        scripts = root / "scripts"
        bin_dir = root / "bin"
        (scripts / "lib").mkdir(parents=True)
        bin_dir.mkdir()
        (root / "tangent-ui" / "target" / "release").mkdir(parents=True)
        shutil.copy2(BUILD_UI, scripts / "build-ui.sh")
        # Not a git checkout, so the shared tree resolves to root/chromium.
        for lib in ("chromium-tree.sh", "chromium_tree.py"):
            shutil.copy2(BUILD_UI.with_name("lib") / lib, scripts / "lib" / lib)
        (scripts / "lib" / "xcode-env.sh").write_text(
            "tangent_select_xcode() { export DEVELOPER_DIR=/test/Xcode; }\n"
        )
        dylib = (
            root
            / "tangent-ui"
            / "target"
            / "release"
            / "libtangent_ui.dylib"
        )
        dylib.write_bytes(b"mapped")
        cargo_marker = root / "cargo-ran"
        fake_cargo = bin_dir / "cargo"
        fake_cargo.write_text(
            f"#!/bin/bash\ntouch {cargo_marker!s}\nexit 0\n"
        )
        fake_cargo.chmod(0o755)
        fake_rustc = bin_dir / "rustc"
        fake_rustc.write_text("#!/bin/bash\nexit 0\n")
        fake_rustc.chmod(0o755)
        fake_rustup = bin_dir / "rustup"
        fake_rustup.write_text(
            "#!/bin/bash\n"
            'case "$2" in\n'
            f"  cargo) echo {fake_cargo!s} ;;\n"
            f"  rustc) echo {fake_rustc!s} ;;\n"
            "  *) exit 1 ;;\n"
            "esac\n"
        )
        fake_rustup.chmod(0o755)
        fake_lsof = bin_dir / "lsof"
        fake_lsof.write_text("#!/bin/bash\necho 4242\nexit 0\n")
        fake_lsof.chmod(0o755)

        env = os.environ.copy()
        env["PATH"] = f"{bin_dir}:/usr/bin:/bin"
        result = subprocess.run(
            ["/bin/bash", str(scripts / "build-ui.sh")],
            cwd=root,
            env=env,
            text=True,
            capture_output=True,
        )

        output = result.stdout + result.stderr
        self.assertNotEqual(result.returncode, 0, output)
        self.assertIn("Tangent is running", output)
        self.assertIn("4242", output)
        self.assertFalse(cargo_marker.exists(), output)

    @unittest.skipUnless(shutil.which("lsof"), "needs lsof")
    def test_one_lookup_finds_a_process_holding_either_file(self) -> None:
        """The gate's own lsof call, with only one of the two files open."""
        source = BUILD_UI.read_text()
        start = source.index('TANGENT_RUNNING_PIDS="$(')
        gate = source[start:source.index('\n)"\n', start) + 4]
        self.assertEqual(gate.count("$TANGENT_LSOF_BIN"), 1)
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        app, dylib = root / "Tangent", root / "libtangent_ui.dylib"

        def running() -> str:
            return subprocess.run(
                ["/bin/bash", "-c", f'set -euo pipefail\n{gate}echo "$TANGENT_RUNNING_PIDS"'],
                env={**os.environ, "TANGENT_LSOF_BIN": shutil.which("lsof"),
                     "TANGENT_APP": str(app), "TANGENT_DYLIB": str(dylib)},
                text=True, capture_output=True, check=True,
            ).stdout.strip()

        self.assertEqual(running(), "")
        dylib.touch()
        # A checkout with a built library and no app yet.
        with dylib.open():
            self.assertEqual(running(), str(os.getpid()))
        app.touch()
        with dylib.open():
            self.assertEqual(running(), str(os.getpid()))
        with app.open():
            self.assertEqual(running(), str(os.getpid()))
        self.assertEqual(running(), "")


if __name__ == "__main__":
    unittest.main()
