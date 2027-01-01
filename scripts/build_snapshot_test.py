#!/usr/bin/env python3
"""build_snapshot.py against a fixture tree: who may create, use and delete one."""

import datetime as dt
import fcntl
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
import unittest
from pathlib import Path

LIB = Path(__file__).resolve().parent / "lib"
SNAPSHOT_PY = LIB / "build_snapshot.py"
TEST_SNAPSHOT = Path(__file__).resolve().parent / "test-snapshot.sh"
sys.path.insert(0, str(LIB))
import build_snapshot  # noqa: E402


def git(repo: Path, *args: str) -> None:
    subprocess.run(["git", "-C", str(repo), *args], check=True, capture_output=True)


class SnapshotTest(unittest.TestCase):
    def setUp(self) -> None:
        self.root = Path(tempfile.mkdtemp(prefix="tangent-snapshot-")).resolve()
        self.addCleanup(shutil.rmtree, self.root, True)
        self.chromium = self.root / "chromium"
        self.src = self.chromium / "src"
        self.build = self.src / "out" / "Tangent"
        self.build.mkdir(parents=True)
        self.version("160.0.1.2")
        (self.build / "build.ninja").write_text("rule x\n")
        unit = self.build / "unit_tests"
        unit.write_text("#!/bin/sh\necho \"unit_tests ran from $0 with $*\"\n")
        unit.chmod(0o755)
        browser = self.build / "tangent_browser_tests"
        browser.write_text("#!/bin/sh\necho \"browser_tests display=$SECANT_OFFSCREEN_DISPLAY args: $*\"\n")
        browser.chmod(0o755)
        self.mine = self.make_checkout("mine")
        self.theirs = self.make_checkout("theirs")
        self.serve(self.mine)
        self.lock = self.root / "build.lock"
        self.lock.touch()
        self.env = {**os.environ, "TANGENT_CHROMIUM_DIR": str(self.chromium),
                    "TANGENT_BUILD_LOCK": str(self.lock)}
        for key in ("TANGENT_UPGRADE_FROM", "TANGENT_UPGRADE_TO", *build_snapshot.LAB):
            self.env.pop(key, None)

    def make_checkout(self, name: str) -> Path:
        checkout = self.root / name
        (checkout / "tangent-chromium").mkdir(parents=True)
        (checkout / "tangent-ui" / "target" / "release").mkdir(parents=True)
        (checkout / "tangent-ui" / "target" / "release" /
         "libtangent_ui.dylib").write_bytes(f"{name} dylib".encode())
        (checkout / "README").write_text(name)
        git(checkout, "init", "-q")
        git(checkout, "add", "README")
        git(checkout, "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qm", name)
        return checkout

    def version(self, version: str) -> None:
        (self.src / "chrome").mkdir(exist_ok=True)
        (self.src / "chrome" / "VERSION").write_text("".join(
            f"{name}={part}\n" for name, part in
            zip(("MAJOR", "MINOR", "BUILD", "PATCH"), version.split("."))))

    def current(self, *targets: str) -> str:
        result = self.run_py("current", "--checkout", str(self.mine), *targets)
        self.assertEqual(result.returncode, 0, result.stderr)
        return result.stdout.strip()

    def serve(self, checkout: Path) -> None:
        link = self.src / "tangent"
        if link.is_symlink():
            link.unlink()
        link.symlink_to(checkout / "tangent-chromium")

    def run_py(self, *args: str, hold_lock: bool = False) -> subprocess.CompletedProcess:
        fd = os.open(self.lock, os.O_RDONLY)
        try:
            if hold_lock:
                fcntl.flock(fd, fcntl.LOCK_EX)
            return subprocess.run(["python3", str(SNAPSHOT_PY), *args], env=self.env,
                                  capture_output=True, text=True)
        finally:
            os.close(fd)

    def create(self, checkout: Path) -> Path:
        result = self.run_py("create", "--checkout", str(checkout), "unit_tests",
                             hold_lock=True)
        self.assertEqual(result.returncode, 0, result.stderr)
        return Path(result.stdout.strip())

    def test_create_clones_output_manifest_and_dylib(self) -> None:
        snapshot = self.create(self.mine)
        self.assertEqual(snapshot.parent, self.src / "out")
        self.assertTrue(snapshot.name.startswith("Tangent-snap-mine-"))
        self.assertEqual((snapshot / "unit_tests").read_bytes(),
                         (self.build / "unit_tests").read_bytes())
        manifest = json.loads((snapshot / "tangent-snapshot" / "manifest.json").read_text())
        self.assertEqual(manifest["checkout"], str(self.mine))
        self.assertFalse(manifest["dirty"])
        self.assertEqual(Path(manifest["dylib"]).read_bytes(), b"mine dylib")
        self.assertEqual(Path(manifest["dylib"]).parent.parent, snapshot)

    def test_snapshot_is_independent_of_the_live_tree(self) -> None:
        snapshot = self.create(self.mine)
        (self.build / "unit_tests").write_text("rebuilt by the next checkout\n")
        (self.mine / "tangent-ui/target/release/libtangent_ui.dylib").write_bytes(b"x")
        self.assertIn(b"unit_tests ran", (snapshot / "unit_tests").read_bytes())
        self.assertEqual((snapshot / "tangent-snapshot" / "libtangent_ui.dylib")
                         .read_bytes(), b"mine dylib")

    def test_dirty_checkout_is_named_dirty(self) -> None:
        (self.mine / "README").write_text("edited")
        self.assertIn("-dirty-", self.create(self.mine).name)

    def test_current_is_the_snapshot_of_exactly_this_code(self) -> None:
        secant = self.root / "secant"
        secant.mkdir()
        (secant / "lib.rs").write_text("one")
        commit = ("-c", "user.name=t", "-c", "user.email=t@t", "commit", "-qam", "x")
        git(secant, "init", "-q")
        git(secant, "add", "lib.rs")
        git(secant, *commit)
        self.assertEqual(self.current("unit_tests"), "")
        snapshot = str(self.create(self.mine))
        self.assertEqual(self.current("unit_tests"), snapshot)
        self.assertEqual(self.current("unit_tests", "chrome"), "")

        self.env["TANGENT_SYNC_ORIGIN"] = "http://localhost"
        self.assertEqual(self.current("unit_tests"), "", "another server is compiled in")
        del self.env["TANGENT_SYNC_ORIGIN"]
        self.env["TANGENT_XCODE"] = "/Applications/Other.app"
        self.assertEqual(self.current("unit_tests"), "", "another Xcode")
        del self.env["TANGENT_XCODE"]
        self.version("160.0.1.3")
        self.assertEqual(self.current("unit_tests"), "", "another Chromium")
        self.version("160.0.1.2")
        self.assertEqual(self.current("unit_tests"), snapshot)

        (secant / "lib.rs").write_text("two")
        self.assertEqual(self.current("unit_tests"), "", "Secant has an uncommitted change")
        git(secant, *commit)
        self.assertEqual(self.current("unit_tests"), "", "another Secant")
        git(secant, "reset", "-q", "--hard", "HEAD~1")
        self.assertEqual(self.current("unit_tests"), snapshot)

        (self.mine / "README").write_text("edited")
        self.assertEqual(self.current("unit_tests"), "", "an uncommitted change")
        git(self.mine, *commit)
        self.assertEqual(self.current("unit_tests"), "", "another commit")

    def test_create_refuses_without_the_build_lock(self) -> None:
        result = self.run_py("create", "--checkout", str(self.mine))
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("only under the build lock", result.stderr)
        self.assertEqual(list((self.src / "out").glob("*snap*")), [])

    def test_create_refuses_when_the_tree_serves_another_checkout(self) -> None:
        self.serve(self.theirs)
        result = self.run_py("create", "--checkout", str(self.mine), hold_lock=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("serves", result.stderr)

    def test_resolve_refuses_another_checkouts_snapshot(self) -> None:
        self.serve(self.theirs)
        theirs = self.create(self.theirs)
        result = self.run_py("resolve", "--checkout", str(self.mine), theirs.name)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn(f"was built from {self.theirs}", result.stderr)
        ok = self.run_py("resolve", "--checkout", str(self.theirs), theirs.name)
        self.assertEqual(ok.stdout.strip(), str(theirs))

    def test_resolve_refuses_paths_outside_out(self) -> None:
        # Real snapshot contents, manifest naming this checkout, in the wrong
        # places: only where a snapshot lives and what it is called may differ.
        snapshot = self.create(self.mine)
        outside = self.root / snapshot.name
        unprefixed = self.src / "out" / "Tangent-copy"
        nested = self.src / "out" / "Tangent" / snapshot.name
        for copy in (outside, unprefixed, nested):
            shutil.copytree(snapshot, copy, symlinks=True)
        for bogus in (str(outside), str(unprefixed), "Tangent-copy", str(nested)):
            result = self.run_py("resolve", "--checkout", str(self.mine), bogus)
            self.assertNotEqual(result.returncode, 0, bogus)
            self.assertIn("is not a snapshot in", result.stderr, bogus)
        ok = self.run_py("resolve", "--checkout", str(self.mine), snapshot.name)
        self.assertEqual(ok.stdout.strip(), str(snapshot))

    def test_test_snapshot_refuses_wrong_checkout_and_runs_own(self) -> None:
        self.serve(self.theirs)
        theirs = self.create(self.theirs)
        self.serve(self.mine)
        mine = self.create(self.mine)
        fake = self.root / "fake-checkout"
        (fake / "scripts" / "lib").mkdir(parents=True)
        shutil.copy2(TEST_SNAPSHOT, fake / "scripts" / "test-snapshot.sh")
        for name in ("build_snapshot.py", "chromium_tree.py", "one_image.py"):
            shutil.copy2(LIB / name, fake / "scripts" / "lib" / name)
        # The script reads its checkout from its own location: make it MINE.
        shutil.copytree(fake / "scripts", self.mine / "scripts")
        script = self.mine / "scripts" / "test-snapshot.sh"
        refused = subprocess.run([str(script), theirs.name, "unit_tests"],
                                 env=self.env, capture_output=True, text=True)
        self.assertNotEqual(refused.returncode, 0)
        self.assertIn("was built from", refused.stderr)
        ran = subprocess.run([str(script), mine.name, "unit_tests", "--x"],
                             env=self.env, capture_output=True, text=True)
        self.assertEqual(ran.returncode, 0, ran.stderr)
        self.assertIn(f"ran from {mine}/unit_tests with --x", ran.stdout)

        def run_browser(**overrides):
            env = {**self.env, "SECANT_OFFSCREEN_DISPLAY": "stale"}
            env.pop("TANGENT_TEST_DISPLAY", None)
            env.update(overrides)
            return subprocess.run([str(script), mine.name, "tangent_browser_tests"],
                                  env=env, capture_output=True, text=True)

        # A fresh clone has no local preference and needs no display helper.
        desktop = run_browser()
        self.assertEqual(desktop.returncode, 0, desktop.stderr)
        self.assertIn("browser_tests display= args:", desktop.stdout)
        self.assertIn(f"--tangent-dylib={mine}/tangent-snapshot/libtangent_ui.dylib",
                      desktop.stdout)

        display = self.mine / "scripts/lib/offscreen_display.py"
        display.write_text("import sys; sys.exit(69)\n")
        refused = run_browser(TANGENT_TEST_DISPLAY="offscreen")
        self.assertEqual(refused.returncode, 69)
        self.assertNotIn("browser_tests display=", refused.stdout)
        invalid = run_browser(TANGENT_TEST_DISPLAY="offscren")
        self.assertEqual(invalid.returncode, 2)
        self.assertNotIn("browser_tests display=", invalid.stdout)

        display.write_text("print(123)\n")
        self.assertIn("browser_tests display=123", run_browser(
            TANGENT_TEST_DISPLAY="offscreen").stdout)
        git(self.mine, "config", "--local", "tangent.testDisplay", "offscreen")
        self.assertIn("browser_tests display=123", run_browser().stdout)
        self.assertIn("browser_tests display= args:", run_browser(
            TANGENT_TEST_DISPLAY="desktop").stdout)

        # A wait keeps its real length on a faster clock. The launcher's limit
        # is real time, and a test that hangs must not take clock times as long.
        for clock, limits in (("1", "10000 90000 240000"), ("3", "30000 270000 330000"),
                              ("16", "160000 360000 420000")):
            ran = run_browser(TANGENT_TEST_DISPLAY="desktop", TANGENT_TEST_CLOCK=clock)
            self.assertIn("--ui-test-action-timeout={} --ui-test-action-max-timeout={} "
                          "--test-launcher-timeout={}".format(*limits.split()), ran.stdout)
        for bogus in ("0", "17", "2.5", "fast"):
            invalid = run_browser(TANGENT_TEST_DISPLAY="desktop", TANGENT_TEST_CLOCK=bogus)
            self.assertEqual(invalid.returncode, 2, bogus)
            self.assertNotIn("browser_tests display=", invalid.stdout)

    def test_gc_keeps_newest_per_checkout_and_spares_protected(self) -> None:
        made = []
        for _ in range(3):
            made.append(self.create(self.mine))
            time.sleep(1.1)  # names and created times have second resolution
        self.serve(self.theirs)
        theirs = self.create(self.theirs)
        gone = build_snapshot.collect(self.src / "out", None, 1, None,
                                      protect=frozenset({made[0]}))
        self.assertEqual([path for path, _ in gone], [made[1]])
        self.assertTrue(made[0].exists() and made[2].exists() and theirs.exists())

    def test_gc_protects_both_sides_of_an_upgrade(self) -> None:
        first = self.create(self.mine)
        time.sleep(1.1)
        second = self.create(self.mine)
        self.env.update(TANGENT_UPGRADE_FROM=first.name, TANGENT_UPGRADE_TO=str(second))
        self.serve(self.theirs)
        unrelated = self.create(self.theirs)
        result = self.run_py("gc", "--checkout", str(self.mine), "--max-age-hours", "0",
                             "--min-free-gb", "0")
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertTrue(first.is_dir() and second.is_dir())
        self.assertFalse(unrelated.exists())

    def test_gc_expires_by_age(self) -> None:
        snapshot = self.create(self.mine)
        later = dt.datetime.now().astimezone() + dt.timedelta(hours=13)
        gone = build_snapshot.collect(self.src / "out", 12, None, None, now=later)
        self.assertEqual([path for path, _ in gone], [snapshot])
        self.assertFalse(snapshot.exists())

    def test_gc_never_deletes_a_snapshot_in_use(self) -> None:
        snapshot = self.create(self.mine)
        runner = snapshot / "sleeper"
        runner.write_text("#!/bin/sh\nsleep 30\n")
        runner.chmod(0o755)
        process = subprocess.Popen([str(runner)])
        self.addCleanup(process.kill)
        later = dt.datetime.now().astimezone() + dt.timedelta(hours=13)
        time.sleep(0.2)
        self.assertEqual(build_snapshot.collect(self.src / "out", 12, 0, 1e9,
                                                now=later), [])
        self.assertTrue(snapshot.exists())

    def test_disk_guard_discards_oldest_unused_one_at_a_time(self) -> None:
        first = self.create(self.mine)
        time.sleep(1.1)
        second = self.create(self.mine)
        gone = build_snapshot.collect(self.src / "out", None, None, 1e9)
        self.assertEqual([path for path, _ in gone], [first])
        self.assertTrue(second.exists())
        self.assertEqual(build_snapshot.collect(self.src / "out", None, None, 0.0), [])

    def test_a_build_short_of_disk_discards_only_its_own(self) -> None:
        self.serve(self.theirs)
        theirs = [self.create(self.theirs)]
        time.sleep(1.1)
        theirs.append(self.create(self.theirs))
        self.serve(self.mine)
        mine = [self.create(self.mine)]
        time.sleep(1.1)
        mine.append(self.create(self.mine))
        result = self.run_py("gc", "--checkout", str(self.mine), "--keep", "1",
                             "--min-free-gb", "1e9", "--protect", str(mine[1]))
        self.assertEqual(result.returncode, 0, result.stderr)
        self.assertFalse(mine[0].exists())
        self.assertTrue(mine[1].exists() and theirs[0].exists() and theirs[1].exists())
        # None of its own is left to discard: still not theirs.
        self.run_py("gc", "--checkout", str(self.mine), "--min-free-gb", "1e9",
                    "--protect", str(mine[1]))
        self.assertTrue(theirs[0].exists() and theirs[1].exists())

    def test_discard_hides_the_snapshot_before_removing_it(self) -> None:
        snapshot = self.create(self.mine)
        build_snapshot.discard(snapshot)
        self.assertFalse(snapshot.exists())
        self.assertEqual(build_snapshot.snapshots(self.src / "out"), [])


if __name__ == "__main__":
    # discard() detaches its rm on purpose; never waiting for it is the point.
    unittest.main(warnings="ignore")
