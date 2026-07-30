#!/usr/bin/env python3
"""Behavior tests for reset-tangent-state.sh's preservation contract."""

from pathlib import Path
import os
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "reset-tangent-state.sh"


class ResetTangentStateTest(unittest.TestCase):
    def test_default_keeps_catalog_that_makes_saved_tabs_reachable(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            profile = root / "profile"
            backup = root / "backups"
            (profile / "Default" / "Sessions").mkdir(parents=True)
            (profile / "Default" / "Sessions" / "session").write_text("tabs")
            (profile / "TangentSpaces.json").write_text(
                '{"spaces":[{"id":"saved-space"}]}'
            )
            (profile / "TangentNotes.json").write_text('{"saved-space":"note"}')
            # SavedTabGroups is deliberately only a marker here: the reset
            # script promises not to mutate it, while TangentSpaces.json is
            # the lookup catalog that keeps its space UUID addressable.
            (profile / "Default" / "SavedTabGroups").write_text("saved rows")

            env = os.environ.copy()
            env["TANGENT_RESET_PROFILE_DIR"] = str(profile)
            env["TANGENT_RESET_BACKUP_ROOT"] = str(backup)
            subprocess.run([str(SCRIPT)], env=env, check=True, text=True)

            self.assertTrue((profile / "TangentSpaces.json").is_file())
            self.assertTrue((profile / "Default" / "SavedTabGroups").is_file())
            self.assertFalse((profile / "TangentNotes.json").exists())
            self.assertFalse((profile / "Default" / "Sessions").exists())

    def test_catalog_reset_is_explicit_and_warns_about_reachability(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            profile = root / "profile"
            profile.mkdir()
            (profile / "TangentSpaces.json").write_text('{"spaces":[]}')
            env = os.environ.copy()
            env["TANGENT_RESET_PROFILE_DIR"] = str(profile)
            env["TANGENT_RESET_BACKUP_ROOT"] = str(root / "backups")

            result = subprocess.run(
                [str(SCRIPT), "--catalog"],
                env=env,
                check=True,
                text=True,
                capture_output=True,
            )

            self.assertFalse((profile / "TangentSpaces.json").exists())
            self.assertIn("unreachable until TangentSpaces.json", result.stdout)


if __name__ == "__main__":
    unittest.main()
