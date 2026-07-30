#!/usr/bin/env python3

import shutil
import subprocess
import tempfile
import unittest
from pathlib import Path


BUNDLER = Path(__file__).with_name("bundle-app.sh")


class BundleAppTest(unittest.TestCase):
    def test_delegates_to_the_chromium_bundle_gateway(self) -> None:
        root = Path(tempfile.mkdtemp())
        self.addCleanup(shutil.rmtree, root)
        scripts = root / "scripts"
        scripts.mkdir()
        shutil.copy2(BUNDLER, scripts / BUNDLER.name)
        gateway = scripts / "build-chromium.sh"
        gateway.write_text(
            '#!/bin/bash\nprintf "%s\\n" "$@" > "$(dirname "$0")/receipt"\n'
        )
        gateway.chmod(0o755)

        result = subprocess.run(
            [str(scripts / BUNDLER.name)],
            text=True,
            capture_output=True,
        )

        self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
        self.assertEqual((scripts / "receipt").read_text(), "chrome\n")


if __name__ == "__main__":
    unittest.main()
