"""Fast checks for the two-snapshot runner. Never launches Chromium."""

from pathlib import Path
import tempfile
import unittest
from unittest.mock import patch

import profile_upgrade as upgrade


class ProfileUpgradeTest(unittest.TestCase):
    def test_missing_skipped_wrong_or_failed_test_cannot_pass(self):
        with tempfile.TemporaryDirectory() as root:
            report = Path(root) / "result.xml"
            case = ('<testcase classname="Suite" name="Read" status="run" '
                    'result="completed"></testcase>')
            for bad in ("", case * 2, case.replace("Read", "Seed"),
                        case.replace('status="run"', 'status="notrun"'),
                        case.replace("completed", "skipped"),
                        case.replace("</testcase>", "<failure/></testcase>")):
                with self.subTest(bad=bad), self.assertRaises(RuntimeError):
                    report.write_text(f"<testsuite>{bad}</testsuite>")
                    upgrade.check_result(report, "Suite.Read")
            report.write_text(f"<testsuite>{case}</testsuite>")
            upgrade.check_result(report, "Suite.Read")

    def test_reject_same_snapshot(self):
        with self.assertRaises(RuntimeError):
            upgrade.exercise(Path("old"), Path("old"))

    def test_reject_rebuilt_baseline_and_dirty_candidate(self):
        old = {"head": "abc", "dirty": False}
        for candidate, error in ((old, "different browser revisions"),
                                 ({"head": "def", "dirty": True}, "Uncommitted")):
            with patch.object(upgrade.build_snapshot, "read_manifest",
                              side_effect=[old, candidate]), self.assertRaisesRegex(RuntimeError, error):
                upgrade.exercise(Path("before"), Path("after"))

    def simulate(self, mutation=None):
        old, new = Path("old"), Path("new")
        calls = []

        def fake(snapshot, profile, test, report, env):
            self.assertEqual(env["TANGENT_UPGRADE_FROM"], str(old))
            self.assertEqual(env["TANGENT_UPGRADE_TO"], str(new))
            self.assertEqual(env["TANGENT_TEST_DISPLAY"], "offscreen")
            calls.append((snapshot, test, profile))
            directory = profile / "aaaaaaaa-1111-4111-8111-111111111111"
            if snapshot == old:
                directory.mkdir()
                (directory / "Secure Preferences").write_text("{}")
                oracle = ("TangentSavedRestartOracle.txt" if "SavedRows" in test
                          else "TangentUpgradeExtension.txt")
                (directory / oracle).write_text("original")
            elif mutation and test == upgrade.DATA:
                mutation(directory)

        with patch.object(upgrade, "launch", fake), patch.object(upgrade, "revision", str):
            upgrade.exercise(old, new)
        self.assertEqual([(s, t) for s, t, _ in calls], [
            (old, "TangentRestoreBrowserTest.PRE_SavedRowsAndFavoritesRoundTripExact"),
            (new, upgrade.SAVED), (new, upgrade.SAVED),
            (old, "TangentProfileUpgradeTest.PRE_PRE_ProfileData"),
            (new, "TangentProfileUpgradeTest.PRE_ProfileData"), (new, upgrade.DATA),
        ])
        profiles = [p for _, _, p in calls]
        self.assertNotEqual(profiles[0], profiles[3])
        self.assertEqual(profiles, [profiles[0]] * 3 + [profiles[3]] * 3)
        self.assertFalse(any(p.exists() for p in profiles))

    def test_launch_order_and_profile_lifetime(self):
        self.simulate()

    def test_reset_is_a_failure_even_when_browser_reports_success(self):
        with self.assertRaisesRegex(RuntimeError, "reset protected preferences"):
            self.simulate(lambda d: (d / "Secure Preferences").write_text(
                '{"prefs":{"preference_reset_time":"123"}}'))

    def test_replaced_directory_fails_even_with_original_contents(self):
        with self.assertRaisesRegex(RuntimeError, "profile directory"):
            self.simulate(lambda d: d.rename(d.with_name("bbbbbbbb-2222-4222-8222-222222222222")))

    def test_new_extension_identity_is_a_failure(self):
        with self.assertRaisesRegex(RuntimeError, "original IDs"):
            self.simulate(lambda d: (d / "TangentUpgradeExtension.txt").write_text("new"))


if __name__ == "__main__":
    unittest.main()
