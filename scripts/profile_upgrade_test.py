"""Fast checks for the two-snapshot runner. Never launches Chromium."""

from contextlib import closing
import json
from pathlib import Path
import sqlite3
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


class FoldersTest(unittest.TestCase):
    """A small folder in the place of a real one, and an upgrade that damages it in one way."""

    REPORT = {"spaces": [{"id": "a", "name": "One"}, {"id": "b", "name": "Two"}],
              "messages": [],
              "data": {"home": {"history": ["y 2", "x 1"], "cookies": ["a", "b"],
                                "sites": {"https://a.test/": "kept"}}},
              "tabs": {"a": {"tabs": [{"id": "t", "pages": ["z", "a"]}]}}}

    def setUp(self):
        directory = tempfile.TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.folders = upgrade.Folders(Path(directory.name) / "folders")

    def browser(self, change=None, damage=None, refuse=()):
        """`change` edits what the new build answers, `damage` what it leaves in the folder."""
        def start(folders, snapshot, step, name, kill=None):
            home = folders.profile / "home"
            if step == "Write":
                (home / "IndexedDB/https_a.test_0.indexeddb.leveldb").mkdir(parents=True)
                (home / "Preferences").write_text('{"zoom": 1, "seen": 1}')
                with closing(sqlite3.connect(home / "Web Data")) as db:
                    db.execute("CREATE TABLE forms (name, value)")
                    db.executemany("INSERT INTO forms VALUES (?, ?)", [("a", 1), ("b", 2)])
                    db.commit()
                return {}
            if name in refuse:
                raise RuntimeError("refused")
            if kill is not None:
                return None
            report = json.loads(json.dumps(self.REPORT))
            if snapshot.name == "new":
                if damage:
                    damage(home)
                if change:
                    change(report)
            if step == "Use" or name in ("new-settled", "back", "forward"):
                report["data"]["home"]["cookies"].append("used")
            (folders.root / f"{name}.json").write_text(json.dumps(report))
            return report
        return patch.object(upgrade.Folders, "start", start)

    def outcome(self, back=True, **kind):
        with self.browser(**kind), patch.object(
                upgrade.build_snapshot, "read_manifest", return_value={}), patch("builtins.print"):
            self.folders.write(Path("old"))
            good = self.folders.check(Path("new"), Path("old") if back else None)
        self.assertFalse(self.folders.profile.exists())
        return good, json.loads((self.folders.root / "faults.json").read_text())

    def test_nothing_changes(self):
        good, faults = self.outcome()
        self.assertTrue(good, faults)
        self.assertIn("back", faults)
        self.assertIn("killed 4", faults)

    def test_every_loss_is_seen(self):
        def reorder(report):
            report["tabs"]["a"]["tabs"][0]["pages"].reverse()
        for change in (lambda r: r["data"]["home"]["history"].pop(),
                       lambda r: r["data"]["home"]["cookies"].pop(),
                       lambda r: r["data"]["home"]["cookies"].append("b"),
                       lambda r: r["data"]["home"]["sites"].clear(),
                       lambda r: r["spaces"].reverse(),
                       lambda r: r["spaces"][0].update(name="Other"),
                       lambda r: r["messages"].append("welcome"), reorder):
            self.setUp()
            good, faults = self.outcome(change=change)
            self.assertFalse(good)
            self.assertTrue(faults["first start"], change)

    def test_what_the_closed_folder_lost_is_seen(self):
        def rows(home):
            with closing(sqlite3.connect(home / "Web Data")) as db:
                db.execute("DELETE FROM forms WHERE name = 'a'")
                db.commit()

        def column(home):
            with closing(sqlite3.connect(home / "Web Data")) as db:
                if len(db.execute("SELECT * FROM forms").description) > 1:
                    db.execute("ALTER TABLE forms DROP COLUMN value")

        def origin(home):
            for path in (home / "IndexedDB").iterdir():
                path.rmdir()
        for damage in (rows, column, origin, lambda home: (home / "Web Data").unlink(missing_ok=True),
                       lambda home: (home / "Preferences").write_text('{"seen": 1}')):
            self.setUp()
            good, faults = self.outcome(damage=damage)
            self.assertFalse(good)
            self.assertTrue(faults["closed"], damage)

    def test_a_new_column_is_no_loss(self):
        def column(home):
            with closing(sqlite3.connect(home / "Web Data")) as db:
                if len(db.execute("SELECT * FROM forms").description) == 2:
                    db.execute("ALTER TABLE forms ADD COLUMN extra DEFAULT 7")
        self.assertTrue(self.outcome(damage=column)[0])

    def test_only_a_version_may_change(self):
        with self.browser(), patch.object(upgrade.build_snapshot, "read_manifest",
                                          return_value={"inputs": {"chromium": "1.19"}}):
            self.folders.write(Path("old"))
        with patch.object(upgrade.build_snapshot, "read_manifest",
                          return_value={"inputs": {"chromium": "1.45"}}):
            for change, right in ((("1.19-x", "1.45-x"), True), (("1.19", "1.46"), False),
                                  (("a", "a b"), False), (("1.19", None), False)):
                self.assertEqual(self.folders.version_only(change, Path("new")), right)

    def test_visits_of_the_comparison_itself_do_not_count(self):
        with self.browser():
            self.folders.kept.mkdir(parents=True)
        (self.folders.kept / "home").mkdir()
        with closing(sqlite3.connect(self.folders.kept / "home/History")) as db:
            db.execute("CREATE TABLE visits (visit_time)")
            db.execute("INSERT INTO visits VALUES (5)")
            db.commit()
        report = {"data": {"home": {"history": ["b 6 later", "a 5 last"]}, "other": {"history": []}}}
        self.assertEqual(self.folders.written_visits(report)["data"]["home"]["history"], ["a 5 last"])

    def test_a_refusal_is_said_and_the_rest_goes_on(self):
        good, faults = self.outcome(refuse=("back", "killed-1-after"))
        self.assertFalse(good)
        self.assertIn("refused", str(faults["back"]))
        self.assertTrue(faults["killed 1"])
        self.assertFalse(faults["killed 2"])

    def test_the_kept_folder_is_never_opened(self):
        with self.browser(), patch.object(upgrade.build_snapshot, "read_manifest", return_value={}):
            self.folders.write(Path("old"))
            first = upgrade.content(self.folders.kept)

        def damage(home):
            (home / "Preferences").write_text("{}")
        with self.browser(damage=damage), patch("builtins.print"), patch.object(
                upgrade.build_snapshot, "read_manifest", return_value={}):
            self.folders.check(Path("new"), None)
        self.assertEqual(upgrade.content(self.folders.kept), first)
        with self.assertRaisesRegex(RuntimeError, "filled already"):
            self.folders.write(Path("old"))


if __name__ == "__main__":
    unittest.main()
