import importlib.util
from pathlib import Path
import tempfile
import unittest

spec = importlib.util.spec_from_file_location("filters", Path(__file__).with_name("check-test-filter.py"))
filters = importlib.util.module_from_spec(spec)
spec.loader.exec_module(filters)


class FilterTest(unittest.TestCase):
    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root = Path(tmp.name)
        src = self.root / "tangent-chromium"
        src.mkdir()
        (src / "a_unittest.cc").write_text('''
// TEST(Missing, Comment)
const char* s = "TEST_F(Not, Real)";
TEST_F(Unit, /* trivia */ First) {}
TEST_F(Unit,
       Second) {}
''')
        (src / "b_browsertest.mm").write_text("IN_PROC_BROWSER_TEST_F(Browser, Slow) {}\n"
                                              "IN_PROC_BROWSER_TEST_F(Browser, Timed) {}")
        self.plan = {"unit_tests": ["Unit.*"], "tangent_browser_tests": ["*-Browser.Timed:Browser.Slow",
                                                "Browser.Timed", "Browser.Slow"]}
        sync = src / "browser/sync"
        sync.mkdir(parents=True)
        (sync / "sync_unittest.cc").write_text("TEST_P(Interrupted, Join) {}")
        self.fake("tangent_sync_unittests", "Crash/Interrupted.\n  Join/0")
        self.fake("unit_tests", "Unit.\n  First\n  Second")
        self.fake("tangent_browser_tests", "Browser.\n  Slow\n  Timed")

    def fake(self, binary, listing):
        path = self.root / binary
        path.write_text(f"#!/bin/sh\necho '{listing}'\n")
        path.chmod(0o755)

    def test_serial_and_parallel(self):
        filters.verify(self.root, self.root, self.plan)

    def test_missing_case_in_registered_suite(self):
        self.fake("unit_tests", "Unit.\n  First")
        with self.assertRaisesRegex(RuntimeError, "Unit.Second not registered"):
            filters.verify(self.root, self.root, self.plan)

    def test_omission_and_duplicate(self):
        self.plan["unit_tests"] = ["Browser.*"]
        self.plan["tangent_browser_tests"][0] = "*"
        with self.assertRaisesRegex(RuntimeError, "(?s)Unit.First.*Browser.Slow"):
            filters.verify(self.root, self.root, self.plan)

    def test_sync_case_must_be_in_its_own_binary(self):
        self.fake("tangent_sync_unittests", "")
        with self.assertRaisesRegex(RuntimeError, "tangent_sync_unittests: Interrupted.Join not registered"):
            filters.verify(self.root, self.root, self.plan)

    def test_a_test_in_two_groups(self):
        self.plan["tangent_browser_tests"][1] = "Browser.Timed:Browser.Slow"
        with self.assertRaisesRegex(RuntimeError, "Browser.Slow must be selected once"):
            filters.verify(self.root, self.root, self.plan)

    def test_a_group_names_a_test_that_is_gone(self):
        self.plan["tangent_browser_tests"][1] += ":Browser.Gone"
        with self.assertRaisesRegex(RuntimeError, "stale real_time test: Browser.Gone"):
            filters.verify(self.root, self.root, self.plan)

    def test_the_real_groups_do_not_overlap(self):
        everything, *apart = filters.filters()["tangent_browser_tests"]
        for group in apart:
            for name in group.split(":"):
                self.assertFalse(filters.selected(name, everything), name)
                self.assertEqual(sum(filters.selected(name, other) for other in apart), 1, name)

    def test_missing_binary(self):
        (self.root / "unit_tests").unlink()
        with self.assertRaisesRegex(RuntimeError, "binary is missing"):
            filters.verify(self.root, self.root, self.plan)


if __name__ == "__main__":
    unittest.main()
