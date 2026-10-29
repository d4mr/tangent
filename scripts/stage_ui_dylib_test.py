#!/usr/bin/env python3
"""stage-ui-dylib.py writes its own output and nothing else.

The output is out/Tangent/libtangent_ui.dylib in the ONE shared tree. When
something leaves a symlink there, to a checkout's Cargo output, following it would make the next
stage -- possibly for another checkout -- overwrite that checkout's Rust build
with the wrong dylib.
"""

import subprocess
import tempfile
import unittest
from pathlib import Path

STAGE = (Path(__file__).resolve().parent.parent
         / "tangent-chromium" / "packaging" / "stage-ui-dylib.py")


class StageUiDylibTest(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp(prefix="tangent-stage-"))
        self.source = self.root / "served" / "libtangent_ui.dylib"
        self.source.parent.mkdir()
        self.source.write_bytes(b"served checkout's dylib")
        self.output = self.root / "out" / "libtangent_ui.dylib"
        self.output.parent.mkdir()

    def stage(self) -> None:
        subprocess.run(["python3", str(STAGE), "--source", str(self.source),
                        "--output", str(self.output)], check=True)

    def test_stages_a_copy(self) -> None:
        self.stage()
        self.assertFalse(self.output.is_symlink())
        self.assertEqual(self.output.read_bytes(), self.source.read_bytes())

    def test_symlinked_output_is_replaced_not_followed(self) -> None:
        other = self.root / "other" / "libtangent_ui.dylib"
        other.parent.mkdir()
        other.write_bytes(b"another checkout's dylib")
        self.output.symlink_to(other)
        self.stage()
        self.assertEqual(other.read_bytes(), b"another checkout's dylib")
        self.assertFalse(self.output.is_symlink())
        self.assertEqual(self.output.read_bytes(), self.source.read_bytes())


if __name__ == "__main__":
    unittest.main()
