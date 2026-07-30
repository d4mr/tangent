#!/usr/bin/env python3
"""Behavior tests for reset-tangent-state.sh's preservation contract."""

from pathlib import Path
import json
import os
import subprocess
import tempfile
import unittest


ROOT = Path(__file__).resolve().parents[1]
SCRIPT = ROOT / "scripts" / "reset-tangent-state.sh"


class ResetTangentStateTest(unittest.TestCase):
    def run_reset(
        self, profile: Path, backup: Path, *arguments: str
    ) -> subprocess.CompletedProcess[str]:
        env = os.environ.copy()
        env["TANGENT_RESET_PROFILE_DIR"] = str(profile)
        env["TANGENT_RESET_BACKUP_ROOT"] = str(backup)
        return subprocess.run(
            [str(SCRIPT), *arguments],
            env=env,
            text=True,
            capture_output=True,
        )

    def only_backup(self, backup_root: Path) -> Path:
        backups = list(backup_root.iterdir())
        self.assertEqual(len(backups), 1, backups)
        return backups[0]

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

    def test_local_state_reset_keeps_an_exact_undo_receipt(self) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            profile = root / "profile"
            backup = root / "backups"
            profile.mkdir()
            original = (
                '{\n  "profile": {"last_active_profiles": '
                '["Profile 7"], "other": true},\n  "unrelated": 42\n}\n'
            )
            (profile / "Local State").write_text(original)

            result = self.run_reset(profile, backup)

            self.assertEqual(result.returncode, 0, result.stdout + result.stderr)
            state = json.loads((profile / "Local State").read_text())
            self.assertEqual(
                state["profile"]["last_active_profiles"], ["Default"]
            )
            receipt = self.only_backup(backup) / "Local State"
            self.assertEqual(receipt.read_text(), original)

    def test_local_state_write_failure_preserves_original_and_exact_backup(
        self,
    ) -> None:
        with tempfile.TemporaryDirectory() as temp:
            root = Path(temp)
            profile = root / "profile"
            backup = root / "backups"
            profile.mkdir()
            local_state = profile / "Local State"
            original = (
                '{"profile":{"last_active_profiles":["Profile 9"]},'
                '"browser":{"enabled_labs_experiments":["keep-me"]}}\n'
            )
            local_state.write_text(original)
            local_state.chmod(0o444)
            profile.chmod(0o555)
            try:
                result = self.run_reset(profile, backup)
            finally:
                profile.chmod(0o755)
                local_state.chmod(0o644)

            self.assertNotEqual(
                result.returncode, 0, result.stdout + result.stderr
            )
            self.assertEqual(local_state.read_text(), original)
            receipt = self.only_backup(backup) / "Local State"
            self.assertEqual(receipt.read_text(), original)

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
