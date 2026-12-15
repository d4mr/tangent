"""Exercise the same Git parser and replay engine used for a real switch."""

import tempfile
import unittest
from pathlib import Path

from lib import patches
from patch_fixture import add_patch


class PatchSeriesTest(unittest.TestCase):
    def setUp(self):
        scratch = tempfile.TemporaryDirectory()
        self.addCleanup(scratch.cleanup)
        self.root = Path(scratch.name)
        self.directory = self.root / "tangent-chromium/patches"
        self.directory.mkdir(parents=True)
        self.tree = self.root / "src"
        self.tree.mkdir()
        self.file = self.tree / "first"
        self.file.write_text("stock\n")
        add_patch(self.root, "first", "stock", "wired")
        self.manifest = self.directory / "manifest.json"

    def test_repository_manifest(self):
        # Check real patch syntax and ownership in CI without a Chromium clone.
        self.assertTrue(patches.targets(Path(__file__).resolve().parents[1]))

    def test_no_partial_apply_on_drift(self):
        (self.directory / "second.patch").write_text(
            "--- a/second\n+++ b/second\n@@ -1 +1 @@\n-wrong\n+new\n")
        self.manifest.write_text('{"fixture.patch":"first","second.patch":"second"}')
        with self.assertRaisesRegex(RuntimeError, "second.patch"):
            patches.apply(self.root, self.tree)
        self.assertEqual(self.file.read_text(), "stock\n")

    def test_pristine_rejects_upstream_already_containing_patch(self):
        patches.apply(self.root, self.tree, pristine=True)
        patches.apply(self.root, self.tree)
        self.assertEqual(self.file.read_text(), "wired\n")
        with self.assertRaisesRegex(RuntimeError, "fixture.patch"):
            patches.apply(self.root, self.tree, pristine=True)

    def test_unique_ownership(self):
        add_patch(self.root, "first", "stock", "else")
        with self.assertRaisesRegex(RuntimeError, "multiply owned"):
            patches.targets(self.root)

    def test_manifest_is_complete_and_unambiguous(self):
        for manifest in ('{}', '{"../fixture.patch":"wrong"}',
                         '{"fixture.patch":"a","fixture.patch":"b"}'):
            self.manifest.write_text(manifest)
            with self.assertRaises((ValueError, RuntimeError)):
                patches.series(self.root)

    def test_never_patch_the_tangent_symlink(self):
        add_patch(self.root, "tangent/browser/source.cc", "old", "new")
        with self.assertRaisesRegex(RuntimeError, "unsafe"):
            patches.targets(self.root)


if __name__ == "__main__":
    unittest.main()
