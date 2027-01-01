#!/usr/bin/env python3
"""one_image.py against the link steps GN writes, with a stand-in linker."""

import shutil
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
import one_image  # noqa: E402

PROGRAM = """\
ldflags = -ignored
build obj/t/main.o: cxx ../../main.cc
  source_name_part = main
build ./tests: link obj/t/main.o obj/shared/both.o | ./liba.dylib.TOC || obj/t/data.stamp ./libopened.dylib
  ldflags = -Wl,-dead_strip -Lsdk/lib
  libs = -lz
  frameworks = -framework AppKit -weak_framework ScreenCaptureKit
  output_dir = .
  solibs = ./liba.dylib ./libb.dylib
  rlibs = obj/r/std.rlib
"""
LIBRARIES = """\
build ./liba.dylib ./liba.dylib.TOC: solink obj/a/a.o obj/shared/both.o obj/a/old.a | ./libb.dylib.TOC
  ldflags = -Fsdk/private -Wl,-install_name,liba
  libs = -lz -lbsm
  frameworks = -framework AppKit
  solibs = ./libb.dylib
  rlibs = obj/r/std.rlib obj/r/more.rlib
build ./libb.dylib ./libb.dylib.TOC: solink obj/b/b.o obj/third_party/sqlite/dev_sqlite3/shim.o
  ldflags = -Lsdk/lib
  solibs = ./liba.dylib
build ./libopened.dylib ./libopened.dylib.TOC: solink obj/opened/o.o
  ldflags = -Lsdk/opened
"""


class OneImageTest(unittest.TestCase):
    def setUp(self) -> None:
        root = Path(tempfile.mkdtemp(prefix="tangent-one-image-"))
        self.addCleanup(shutil.rmtree, root, True)
        self.build = root / "src/out/Tangent"
        (self.build / "obj/libs").mkdir(parents=True)
        (self.build / "obj/tests.ninja").write_text(PROGRAM)
        (self.build / "obj/libs/libs.ninja").write_text(LIBRARIES)
        (self.build / "tests").write_text("many images")
        self.linker = root / "src/out/Tangent" / one_image.CLANG
        self.linker = Path(str(self.linker.resolve()))
        self.linker.parent.mkdir(parents=True)

    def stand_in(self, script: str) -> None:
        self.linker.write_text(f"#!/bin/sh\n{script}\n")
        self.linker.chmod(0o755)

    def test_takes_every_object_of_the_linked_libraries_once(self) -> None:
        flags, contents = one_image.command(one_image.link_steps(self.build), "tests")
        self.assertEqual(contents, [
            "obj/t/main.o", "obj/shared/both.o", "obj/a/a.o", "obj/a/old.a", "obj/b/b.o",
            "-framework AppKit", "-weak_framework ScreenCaptureKit",
            "-lz", "-lbsm", "obj/r/std.rlib", "obj/r/more.rlib"])
        # The libraries' search paths come along, their names don't.
        self.assertEqual(flags, ["-Lsdk/lib", "-Fsdk/private", "-Wl,-dead_strip", "-Lsdk/lib"])

    def test_replaces_the_program(self) -> None:
        self.stand_in('echo "$@" >> arguments; while [ "$1" != -o ]; do shift; done\n'
                      'echo one image > "$2"; chmod +x "$2"')
        one_image.link(self.build, "tests")
        self.assertIn(one_image.PRIVATE, (self.build / "arguments").read_text())
        self.assertEqual((self.build / "tests").read_text(), "one image\n")
        self.assertEqual([p.name for p in self.build.glob("tests*")
                          if p.suffix not in (".rsp", ".o")], ["tests"])
        self.assertTrue((self.build / "tests.one-image.rsp").read_text()
                        .startswith("tests.clock.o\nobj/t/main.o\n"))

    def test_a_failed_link_is_reported_and_leaves_the_program(self) -> None:
        self.stand_in('while [ "$1" != -o ]; do shift; done\n'
                      'echo half > "$2"; echo "duplicate symbol: twice" >&2; exit 1')
        with self.assertRaisesRegex(one_image.LinkError, "duplicate symbol: twice"):
            one_image.link(self.build, "tests")
        self.assertEqual((self.build / "tests").read_text(), "many images")
        self.assertFalse((self.build / "tests.one-image").exists())

    def test_an_unknown_library_is_an_error(self) -> None:
        (self.build / "obj/libs/libs.ninja").write_text(
            LIBRARIES.replace("build ./libb.dylib", "build ./libc.dylib"))
        with self.assertRaisesRegex(one_image.LinkError, "libb.dylib"):
            one_image.command(one_image.link_steps(self.build), "tests")


if __name__ == "__main__":
    unittest.main()
