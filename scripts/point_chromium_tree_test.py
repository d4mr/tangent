#!/usr/bin/env python3
"""Switching the shared Chromium tree between checkouts never leaves a stale output.

The tree is modelled with Siso's staleness rule -- an output rebuilds when an
input's mtime is newer than it, and for no other reason -- as in
siso v1.6.3 (see point-chromium-tree.py). Under that
rule a switch is correct when, for every output, either it was built from the
input bytes the tree presents now or that input is newer than it. That
invariant is checked after every operation of explicit scenarios and of a
seeded random sequence of switches, edits and builds. The precision cases
(a round trip that never built is free) are asserted separately, because a
policy that touches everything also satisfies the invariant.
"""

import fcntl
import os
import random
import shutil
import subprocess
import sys
import tempfile
import textwrap
import time
import unittest
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
POINT = SCRIPTS / "point-chromium-tree.py"

# Tree path -> what it is built into. The stock files are edited by wiring.
INPUTS = ("tangent/same.cc", "tangent/diff.cc", "tangent/packaging/lib.dylib",
          "chrome/one.cc", "chrome/two.cc", "chrome/three.cc")
BRANDING = {
    "branding/theme/tangent/BRANDING": "b",
    "branding/theme/default_100_percent/tangent/product_logo_32.png": "p",
    "branding/theme/default_200_percent/tangent/product_logo_32.png": "p",
    "branding/vector_icons/tangent/product.icon": "i",
}


class SharedTreeFixture:
    def __init__(self, root: Path) -> None:
        self.root = root
        self.src = root / "chromium" / "src"
        (self.src / "chrome").mkdir(parents=True)
        for name in ("one", "two", "three"):
            (self.src / "chrome" / f"{name}.cc").write_text("upstream\n")
        self.git("init", "-q")
        self.git("add", "-A")
        self.git("-c", "user.email=t@t", "-c", "user.name=t",
                 "commit", "-qm", "pristine")
        self.out = root / "out"
        self.out.mkdir()
        self.lock = root / "build.lock"
        self.lock.touch()
        self.env = dict(os.environ, TANGENT_CHROMIUM_DIR=str(root / "chromium"),
                        TANGENT_BUILD_LOCK=str(self.lock))

    def git(self, *args: str) -> None:
        subprocess.run(["git", "-C", str(self.src), *args], check=True)

    def checkout(self, name: str, diff: str, wired: str, dylib: str) -> Path:
        """A Tangent checkout: same.cc is shared, diff.cc and the wiring differ."""
        checkout = self.root / name
        tangent = checkout / "tangent-chromium"
        (tangent / "patches").mkdir(parents=True)
        (checkout / "scripts").mkdir()
        (checkout / "scripts" / "apply-chromium-compat.py").write_text("")
        for rel, text in BRANDING.items():
            (tangent / rel).parent.mkdir(parents=True, exist_ok=True)
            (tangent / rel).write_text(text)
        (tangent / "same.cc").write_text("same\n")
        (tangent / "diff.cc").write_text(f"{diff}\n")
        (tangent / "patches" / "apply-wiring.py").write_text(textwrap.dedent(f"""\
            import pathlib, sys
            src = pathlib.Path(sys.argv[1])
            for name, new in (("chrome/one.cc", "wired-one\\n"),
                              ("chrome/{wired}", "wired-{name}\\n")):
                path = src / name
                path.write_text(path.read_text().replace("upstream\\n", new))
            """))
        # The dylib reaches the tree the way the real one does: a relative
        # symlink inside tangent-chromium/ to the checkout's Cargo output.
        release = checkout / "tangent-ui" / "target" / "release"
        release.mkdir(parents=True)
        (release / "lib.dylib").write_text(f"{dylib}\n")
        (tangent / "packaging").mkdir()
        (tangent / "packaging" / "lib.dylib").symlink_to(
            "../../tangent-ui/target/release/lib.dylib")
        return checkout

    def run_point(self, *args: str) -> subprocess.CompletedProcess:
        handle = os.open(self.lock, os.O_RDONLY)
        try:
            fcntl.flock(handle, fcntl.LOCK_EX)
            return subprocess.run(
                [sys.executable, str(POINT), *args], env=self.env,
                capture_output=True, text=True)
        finally:
            os.close(handle)

    def point(self, checkout: Path) -> None:
        result = self.run_point("--checkout", str(checkout))
        assert result.returncode == 0, result.stdout + result.stderr

    def dirty(self) -> set[str]:
        """What Siso would rebuild: inputs newer than their outputs."""
        stale = set()
        for rel in INPUTS:
            built = self.out / rel.replace("/", "_")
            if (not built.exists()
                    or (self.src / rel).stat().st_mtime_ns
                    > built.stat().st_mtime_ns):
                stale.add(rel)
        return stale

    def build(self, during=None) -> set[str]:
        """A Siso run: record, decide, then compile. `during` runs between
        the decision and the compile, like an edit landing mid-build."""
        result = self.run_point("--record")
        assert result.returncode == 0, result.stdout + result.stderr
        rebuilt = self.dirty()
        if during is not None:
            during()
        time.sleep(0.002)
        for rel in rebuilt:
            (self.out / rel.replace("/", "_")).write_bytes(
                (self.src / rel).read_bytes())
        return rebuilt

    def stale_outputs(self) -> list[str]:
        """Outputs whose bytes differ from their input while Siso calls them clean."""
        return [rel for rel in INPUTS
                if (self.out / rel.replace("/", "_")).exists()
                and rel not in self.dirty()
                and (self.out / rel.replace("/", "_")).read_bytes()
                != (self.src / rel).read_bytes()]


class PointChromiumTreeTest(unittest.TestCase):
    def setUp(self) -> None:
        root = Path(tempfile.mkdtemp()).resolve()
        self.addCleanup(shutil.rmtree, root)
        self.tree = SharedTreeFixture(root)
        self.a = self.tree.checkout("a", "alpha", "two.cc", "rust-a")
        time.sleep(0.01)
        self.b = self.tree.checkout("b", "beta", "three.cc", "rust-b")

    def assert_correct(self) -> None:
        self.assertEqual(self.tree.stale_outputs(), [])

    def test_switch_refuses_without_the_build_lock(self) -> None:
        result = subprocess.run(
            [sys.executable, str(POINT), "--checkout", str(self.a)],
            env=self.tree.env, capture_output=True, text=True)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("build lock", result.stderr)
        self.assertFalse((self.tree.src / "tangent").exists())

    def test_different_older_file_is_rebuilt(self) -> None:
        # The trap that makes a bare symlink flip wrong: B's diff.cc differs
        # but is OLDER than A's outputs, so Siso alone would keep A's.
        self.tree.point(self.a)
        self.tree.build()
        os.utime(self.b / "tangent-chromium" / "diff.cc", (0, 0))
        self.tree.point(self.b)
        self.assertIn("tangent/diff.cc", self.tree.dirty())
        self.tree.build()
        self.assert_correct()
        self.assertEqual(
            (self.tree.out / "tangent_diff.cc").read_text(), "beta\n")

    def test_switch_rebuilds_exactly_what_differs(self) -> None:
        self.tree.point(self.a)
        self.tree.build()
        self.assertEqual(self.tree.dirty(), set())
        self.tree.point(self.b)
        self.assertEqual(self.tree.dirty(), {
            "tangent/diff.cc", "tangent/packaging/lib.dylib",
            "chrome/two.cc", "chrome/three.cc"})
        self.assert_correct()

    def test_round_trip_without_a_build_is_free(self) -> None:
        self.tree.point(self.a)
        self.tree.build()
        self.tree.point(self.b)
        self.tree.point(self.a)
        self.assertEqual(self.tree.dirty(), set())
        self.assert_correct()

    def test_identical_checkout_with_fresh_mtimes_is_free(self) -> None:
        self.tree.point(self.a)
        self.tree.build()
        clone = self.tree.root / "a-clone"
        shutil.copytree(self.a, clone, symlinks=True)
        for path in clone.rglob("*"):
            if path.is_file() and not path.is_symlink():
                path.touch()
        self.tree.point(clone)
        self.assertEqual(self.tree.dirty(), set())

    def test_first_switch_without_a_record_is_free(self) -> None:
        # The real tree's first run: built before the record existed. The
        # tree as it stands is the baseline; nothing may be touched.
        self.tree.point(self.a)
        self.tree.build()
        (self.tree.root / "chromium" / "tangent-presented-inputs.json").unlink()
        self.tree.point(self.a)
        self.assertEqual(self.tree.dirty(), set())

    def test_first_switch_to_another_checkout_without_a_record(self) -> None:
        self.tree.point(self.a)
        self.tree.build()
        (self.tree.root / "chromium" / "tangent-presented-inputs.json").unlink()
        self.tree.point(self.b)
        self.assertEqual(self.tree.dirty(), {
            "tangent/diff.cc", "tangent/packaging/lib.dylib",
            "chrome/two.cc", "chrome/three.cc"})
        self.assert_correct()

    def test_staying_on_a_checkout_never_touches_its_files(self) -> None:
        # Sessions edit the served checkout while it builds; rewriting their
        # mtimes for nothing makes editors report phantom changes.
        self.tree.point(self.a)
        self.tree.build()
        diff = self.a / "tangent-chromium" / "diff.cc"
        diff.write_text("edited\n")
        before = diff.stat().st_mtime_ns
        self.tree.point(self.a)
        self.assertEqual(diff.stat().st_mtime_ns, before)
        self.assertIn("tangent/diff.cc", self.tree.dirty())

    def test_edit_landing_mid_build_voids_the_record(self) -> None:
        # Siso compiled the edited bytes, so the snapshot taken when the
        # build began no longer has a correct verdict: a later revert to the
        # snapshot's bytes must rebuild, not borrow the snapshot's mtime.
        self.tree.point(self.a)
        self.tree.build()
        diff = self.a / "tangent-chromium" / "diff.cc"
        diff.write_text("alpha 2\n")
        self.tree.build(during=lambda: diff.write_text("alpha 3\n"))
        self.assertEqual(
            (self.tree.out / "tangent_diff.cc").read_text(), "alpha 3\n")
        diff.write_text("alpha 2\n")
        self.tree.point(self.a)
        self.assertIn("tangent/diff.cc", self.tree.dirty())
        self.assert_correct()

    def test_unwired_stock_edit_is_left_alone(self) -> None:
        # Nobody's wiring names it, so a switch has no business with it;
        # check-wiring-complete.py is the gate that reports it.
        self.tree.point(self.a)
        (self.tree.src / "chrome" / "three.cc").write_text("hand edit\n")
        self.tree.point(self.a)
        self.assertEqual(
            (self.tree.src / "chrome" / "three.cc").read_text(), "hand edit\n")

    def test_overwritten_unknown_wired_content_is_backed_up(self) -> None:
        self.tree.point(self.a)
        (self.tree.src / "chrome" / "two.cc").write_text("hand edit\n")
        self.tree.point(self.b)
        self.assertEqual(
            (self.tree.src / "chrome" / "two.cc").read_text(), "upstream\n")
        backups = list((self.tree.root / "chromium" /
                        "stock-edit-backups").glob("*.diff"))
        self.assertEqual(len(backups), 1)
        self.assertIn("+hand edit", backups[0].read_text())

    def test_nested_repo_file_is_wired_restored_and_backed_up(self) -> None:
        # devtools-frontend is its own repository inside chromium/src; its
        # pristine text is that repository's HEAD, never chromium/src's.
        nested = self.tree.src / "third_party" / "front" / "src"
        (nested / "app").mkdir(parents=True)
        (nested / "app" / "main.ts").write_text("upstream\n")
        for args in (("init", "-q"), ("add", "-A"),
                     ("-c", "user.email=t@t", "-c", "user.name=t",
                      "commit", "-qm", "front")):
            subprocess.run(["git", "-C", str(nested), *args], check=True)
        wiring = self.b / "tangent-chromium" / "patches" / "apply-wiring.py"
        wiring.write_text(wiring.read_text() + textwrap.dedent("""\
            path = src / "third_party/front/src/app/main.ts"
            path.write_text(path.read_text().replace("upstream\\n", "wired-b\\n"))
            """))
        live = nested / "app" / "main.ts"
        self.tree.point(self.b)
        self.assertEqual(live.read_text(), "wired-b\n")
        self.tree.point(self.a)
        self.assertEqual(live.read_text(), "upstream\n")
        self.tree.point(self.b)
        live.write_text("hand edit\n")
        self.tree.point(self.a)
        self.assertEqual(live.read_text(), "upstream\n")
        backups = list((self.tree.root / "chromium" /
                        "stock-edit-backups").glob("*.diff"))
        self.assertEqual(len(backups), 1)
        self.assertIn("+hand edit", backups[0].read_text())
        self.assertIn("b/third_party/front/src/app/main.ts",
                      backups[0].read_text())

    def test_random_switches_edits_and_builds_never_go_stale(self) -> None:
        rng = random.Random(20261029)
        checkouts = [self.a, self.b]
        editable = ("same.cc", "diff.cc")
        def edit(checkout: Path, revert: bool) -> None:
            # An ordinary edit: new bytes, current mtime (what editors and
            # git do).
            path = checkout / "tangent-chromium" / rng.choice(editable)
            path.write_text("same\n" if revert else f"edit {rng.random()}\n")

        served = self.a
        self.tree.point(served)
        for _ in range(60):
            op = rng.choice(("switch", "switch", "build", "build-mid-edit",
                             "edit", "revert"))
            target = rng.choice(checkouts)
            if op == "switch":
                self.tree.point(target)
                served = target
            elif op == "build":
                self.tree.build()
            elif op == "build-mid-edit":
                self.tree.build(during=lambda: edit(served, rng.random() < 0.5))
            else:
                edit(target, op == "revert")
            self.assert_correct()


class BuildInputsStayInsideTangentTest(unittest.TestCase):
    """The switch re-points //tangent and manages mtimes only under it.

    A GN path that leaves //tangent (an absolute path, or one climbing out of
    the Chromium checkout) names one fixed checkout -- the main one -- whichever
    checkout the tree serves, and its files never get the switch's mtimes.
    Such inputs reach GN through a tracked symlink inside //tangent instead
    (packaging/libtangent_ui.dylib, include/tangent_gpui.h).
    """

    ESCAPES = ('"abspath"', '"//../', '"/Users/', "/../../")

    def test_no_gn_file_reaches_outside_tangent(self) -> None:
        tangent = SCRIPTS.parent / "tangent-chromium"
        offenders = []
        for path in sorted([*tangent.rglob("*.gn"), *tangent.rglob("*.gni")]):
            for number, line in enumerate(path.read_text().splitlines(), 1):
                code = line.split("#", 1)[0]
                if any(escape in code for escape in self.ESCAPES):
                    offenders.append(f"{path.relative_to(tangent)}:{number}: "
                                     f"{line.strip()}")
        self.assertEqual(offenders, [])


if __name__ == "__main__":
    unittest.main()
