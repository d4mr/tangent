#!/usr/bin/env python3
"""Tests for stage-sparkle.py. Pure Python fixtures: no Xcode, no network.

  python3 -I tangent-chromium/packaging/stage_sparkle_test.py
"""

import base64
import importlib.util
import os
from pathlib import Path
import plistlib
import struct
import subprocess
import tempfile
import unittest

HERE = Path(__file__).resolve().parent
SPEC = importlib.util.spec_from_file_location("stage_sparkle", HERE / "stage-sparkle.py")
ss = importlib.util.module_from_spec(SPEC)
SPEC.loader.exec_module(ss)

ARM64 = ss.CPU_TYPES["arm64"]
X86_64 = ss.CPU_TYPES["x86_64"]
KEY = base64.b64encode(bytes(range(32))).decode()
FEED = "https://updates.tangent.place/macos/nightly/arm64/appcast.xml"


def thin(cputype, dylibs):
    commands = b""
    for name in dylibs:
        raw = name.encode() + b"\0"
        raw += b"\0" * (-len(raw) % 8)
        commands += struct.pack("<IIIIII", 0xC, 24 + len(raw), 24, 0, 0, 0) + raw
    header = struct.pack("<IiiIIIII", 0xFEEDFACF, cputype, 0, 6,
                         len(dylibs), len(commands), 0, 0)
    return header + commands


def fat(slices):
    count = len(slices)
    offset = 8 + 20 * count
    offset += -offset % 16
    header = struct.pack(">II", 0xCAFEBABE, count)
    body = b""
    for cputype, data in slices:
        header += struct.pack(">iiIII", cputype, 0, offset + len(body), len(data), 4)
        body += data
    header += b"\0" * (offset - len(header))
    return header + body


def write(path, data, executable=True):
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(data)
    path.chmod(0o755 if executable else 0o644)


SYSTEM = "/usr/lib/libSystem.B.dylib"


def make_framework(root, version="2.11.0", sparkle_links=(SYSTEM,), cputype=ARM64):
    framework = root / "input" / "Sparkle.framework"
    versions = framework / "Versions" / "B"
    write(versions / "Sparkle", thin(cputype, list(sparkle_links)))
    write(versions / "Autoupdate", thin(cputype, [SYSTEM]))
    write(versions / "Updater.app" / "Contents" / "MacOS" / "Updater",
          thin(cputype, [SYSTEM]))
    write(versions / "XPCServices" / "Downloader.xpc" / "Contents" / "MacOS" /
          "Downloader", thin(cputype, [SYSTEM]))
    write(versions / "Resources" / "Info.plist", plistlib.dumps({
        "CFBundleIdentifier": "org.sparkle-project.Sparkle",
        "CFBundleShortVersionString": version,
        "CFBundleVersion": "2047",
    }), executable=False)
    os.symlink("B", framework / "Versions" / "Current")
    os.symlink("Versions/Current/Sparkle", framework / "Sparkle")
    os.symlink("Versions/Current/Resources", framework / "Resources")
    return framework


def make_app(root, bundle_id="place.tangent.browser.nightly"):
    app = root / "Tangent.app"
    contents = app / "Contents"
    write(contents / "Info.plist", plistlib.dumps({
        "CFBundleIdentifier": bundle_id,
        "CFBundleShortVersionString": "1.2.3",
        "CFBundleVersion": "1001",
        "CFBundleExecutable": "Tangent",
    }), executable=False)
    write(contents / "MacOS" / "Tangent", thin(ARM64, [SYSTEM]))
    framework = contents / "Frameworks" / "Tangent Framework.framework"
    write(framework / "Versions" / "1" / "Tangent Framework", thin(ARM64, [SYSTEM]))
    write(framework / "Versions" / "1" / "Helpers" / "Tangent Helper.app" /
          "Contents" / "MacOS" / "Tangent Helper", thin(ARM64, [SYSTEM]))
    return app


class Fixture(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        self.app = make_app(self.root)

    def tearDown(self):
        self._tmp.cleanup()

    def stage(self, framework, **overrides):
        args = dict(framework=framework, sha256=ss.tree_digest(framework),
                    app=self.app, feed_url=FEED, public_ed_key=KEY,
                    channel="nightly", arch="arm64")
        args.update(overrides)
        ss.stage(**args)

    def info(self):
        return plistlib.loads((self.app / "Contents" / "Info.plist").read_bytes())


class MachOTest(unittest.TestCase):
    def test_thin_and_fat_dylibs(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "bin"
            path.write_bytes(fat([(X86_64, thin(X86_64, ["/a"])),
                                  (ARM64, thin(ARM64, ["/b", "/c"]))]))
            self.assertEqual(ss.macho_info(path), {X86_64: ["/a"], ARM64: ["/b", "/c"]})
            path.write_bytes(b"#!/bin/sh\n")
            self.assertIsNone(ss.macho_info(path))


class StageTest(Fixture):
    def test_stage_then_verify(self):
        framework = make_framework(self.root)
        self.stage(framework)
        info = self.info()
        self.assertEqual(info["SUFeedURL"], FEED)
        self.assertEqual(info["SUPublicEDKey"], KEY)
        for key in ("SUVerifyUpdateBeforeExtraction", "SURequireSignedFeed",
                    "SURequireFeedBundleIdentifier", "SUEnableAutomaticChecks"):
            self.assertIs(info[key], True, key)
        self.assertEqual(info["SUScheduledCheckInterval"], 21600)
        # The untouched participant: the app's own version facts.
        self.assertEqual(info["CFBundleVersion"], "1001")
        staged = ss.staged_framework(self.app)
        self.assertEqual(ss.tree_digest(staged), ss.tree_digest(framework))
        ss.verify(self.app, signed=False, arch="arm64", expect_absent=False)

    def test_digest_mismatch_stages_nothing(self):
        framework = make_framework(self.root)
        digest = ss.tree_digest(framework)
        write(framework / "Versions" / "B" / "Autoupdate", thin(ARM64, ["/evil"]))
        with self.assertRaisesRegex(ss.SparkleError, "does not match"):
            self.stage(framework, sha256=digest)
        self.assertFalse(ss.staged_framework(self.app).exists())
        self.assertNotIn("SUFeedURL", self.info())

    def test_webkit_linked_framework_is_refused(self):
        framework = make_framework(self.root, sparkle_links=[
            SYSTEM, "/System/Library/Frameworks/WebKit.framework/Versions/A/WebKit"])
        with self.assertRaisesRegex(ss.SparkleError, "links WebKit"):
            self.stage(framework)

    def test_unreviewed_version_is_refused(self):
        with self.assertRaisesRegex(ss.SparkleError, "expected the reviewed"):
            self.stage(make_framework(self.root, version="2.10.0"))

    def test_missing_architecture_is_refused(self):
        with self.assertRaisesRegex(ss.SparkleError, "no arm64 slice"):
            self.stage(make_framework(self.root, cputype=X86_64))

    def test_escaping_symlink_is_refused(self):
        framework = make_framework(self.root)
        os.symlink("../../../../outside", framework / "Versions" / "B" / "Leak")
        with self.assertRaisesRegex(ss.SparkleError, "escapes"):
            self.stage(framework)

    def test_feed_and_key_are_validated(self):
        framework = make_framework(self.root)
        with self.assertRaisesRegex(ss.SparkleError, "HTTPS"):
            self.stage(framework, feed_url="http://updates.tangent.place/a.xml")
        with self.assertRaisesRegex(ss.SparkleError, "32"):
            self.stage(framework, public_ed_key=base64.b64encode(b"x" * 64).decode())
        self.assertFalse(ss.staged_framework(self.app).exists())

    def test_channel_must_match_both_bundle_and_feed(self):
        framework = make_framework(self.root)
        with self.assertRaisesRegex(ss.SparkleError, "bundle identifier"):
            self.stage(framework, channel="stable")
        with self.assertRaisesRegex(ss.SparkleError, "feed must match"):
            self.stage(framework, feed_url=FEED.replace("nightly", "stable"))

    def test_dev_bundle_is_refused(self):
        self.app = make_app(self.root / "dev", bundle_id="place.tangent.browser.dev")
        with self.assertRaisesRegex(ss.SparkleError, "Dev builds"):
            self.stage(make_framework(self.root))

    def test_second_stage_is_refused(self):
        framework = make_framework(self.root)
        self.stage(framework)
        with self.assertRaisesRegex(ss.SparkleError, "already"):
            self.stage(framework)


class VerifyTest(Fixture):
    def test_unopted_package_is_absent(self):
        ss.verify(self.app, signed=False, arch="arm64", expect_absent=True)

    def test_half_configured_package_fails_absent_check(self):
        info = self.info()
        info["SUFeedURL"] = FEED
        (self.app / "Contents" / "Info.plist").write_bytes(plistlib.dumps(info))
        with self.assertRaisesRegex(ss.SparkleError, "carries Sparkle"):
            ss.verify(self.app, signed=False, arch="arm64", expect_absent=True)

    def test_helper_linking_sparkle_fails(self):
        self.stage(make_framework(self.root))
        helper = next(self.app.rglob("Tangent Helper"))
        write(helper, thin(ARM64, [
            SYSTEM, "@rpath/Sparkle.framework/Versions/B/Sparkle"]))
        with self.assertRaisesRegex(ss.SparkleError, "must be dlopened"):
            ss.verify(self.app, signed=False, arch="arm64", expect_absent=False)

    def test_stamped_sparkle_version_fails(self):
        # The release stamper must skip third-party bundles; prove a stamped
        # Sparkle plist cannot pass.
        self.stage(make_framework(self.root))
        plist = ss.framework_version_dir(ss.staged_framework(self.app)) / \
            "Resources" / "Info.plist"
        data = plistlib.loads(plist.read_bytes())
        data["CFBundleShortVersionString"] = "1.2.3"
        plist.write_bytes(plistlib.dumps(data))
        with self.assertRaisesRegex(ss.SparkleError, "expected the reviewed"):
            ss.verify(self.app, signed=False, arch="arm64", expect_absent=False)

    def test_weakened_plist_fails(self):
        self.stage(make_framework(self.root))
        info = self.info()
        info["SURequireSignedFeed"] = False
        (self.app / "Contents" / "Info.plist").write_bytes(plistlib.dumps(info))
        with self.assertRaisesRegex(ss.SparkleError, "SURequireSignedFeed"):
            ss.verify(self.app, signed=False, arch="arm64", expect_absent=False)


class SignTest(Fixture):
    def test_inside_out_order(self):
        self.stage(make_framework(self.root))
        plan = ss.sign_plan(self.app, "IDENTITY")
        targets = [Path(command[-1]).name for command in plan]
        self.assertEqual(targets, ["Downloader.xpc", "Autoupdate", "Updater.app",
                                   "Sparkle.framework"])
        for command in plan:
            self.assertIn("runtime", command)
            self.assertIn("--timestamp", command)
            self.assertEqual(command[command.index("--sign") + 1], "IDENTITY")
        self.assertIn("--preserve-metadata=entitlements", plan[0])
        self.assertNotIn("--preserve-metadata=entitlements", plan[1])

    def test_sign_runs_then_verifies(self):
        self.stage(make_framework(self.root))
        calls = []
        ss.sign(self.app, "IDENTITY", dry_run=False,
                runner=lambda command: calls.append(command))
        self.assertEqual(len(calls), 8)
        self.assertTrue(all("--force" in c for c in calls[:4]))
        self.assertTrue(all("--verify" in c for c in calls[4:]))

    def test_signed_verify_rejects_foreign_team(self):
        self.stage(make_framework(self.root))

        def runner(command):
            team = "OTHERTEAM1" if command[-1].endswith("Autoupdate") else "TANGENTTM1"
            return subprocess.CompletedProcess(command, 0, "", f"TeamIdentifier={team}\n")

        with self.assertRaisesRegex(ss.SparkleError, "differs"):
            ss.verify(self.app, signed=True, arch="arm64", expect_absent=False,
                      runner=runner)

    def test_signed_verify_accepts_one_team(self):
        self.stage(make_framework(self.root))

        def runner(command):
            return subprocess.CompletedProcess(command, 0, "", "TeamIdentifier=TANGENTTM1\n")

        ss.verify(self.app, signed=True, arch="arm64", expect_absent=False,
                  runner=runner)

    def test_nothing_staged_cannot_sign(self):
        with self.assertRaisesRegex(ss.SparkleError, "nothing staged"):
            ss.sign_plan(self.app, "IDENTITY")


if __name__ == "__main__":
    unittest.main()
