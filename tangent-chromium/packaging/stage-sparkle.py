#!/usr/bin/env python3
"""Stage, sign and verify Tangent's opt-in Sparkle 2 framework (docs/releases.md).

scripts/package-release.sh is the only caller. Sparkle is opt-in: when the
operator supplies no framework the package carries neither Sparkle nor any SU*
key, and `verify --expect-absent` proves it.

  stage-sparkle.py digest FRAMEWORK
  stage-sparkle.py check-framework --framework F --sha256 HEX [--arch arm64]
  stage-sparkle.py stage --framework F --sha256 HEX --app APP --feed-url URL \
      --public-ed-key KEY --channel NAME [--arch arm64]
  stage-sparkle.py sign --app APP --identity ID [--dry-run]
  stage-sparkle.py verify --app APP [--signed] [--arch arm64]
  stage-sparkle.py verify --app APP --expect-absent

Facts owned here: which framework bytes ship (the operator's pinned tree
digest), where they live (outer Contents/Frameworks only), the SU* keys of the
outer Info.plist, and the inside-out signing order of Sparkle's nested code.
"""

import argparse
import base64
import hashlib
import json
import os
from pathlib import Path
import plistlib
import shutil
import struct
import subprocess
import sys

SPARKLE_VERSION = "2.11.0"
SPARKLE_BUNDLE_ID = "org.sparkle-project.Sparkle"
FRAMEWORK_NAME = "Sparkle.framework"
SCHEDULED_CHECK_INTERVAL = 6 * 60 * 60

MACHO_MAGICS = {
    b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf", b"\xcf\xfa\xed\xfe", b"\xce\xfa\xed\xfe",
}
CPU_TYPES = {"arm64": 0x0100000C, "x86_64": 0x01000007}
DYLIB_COMMANDS = {
    0xC,  # LC_LOAD_DYLIB
    0x80000018,  # LC_LOAD_WEAK_DYLIB
    0x8000001F,  # LC_REEXPORT_DYLIB
    0x20,  # LC_LAZY_LOAD_DYLIB
    0x80000023,  # LC_LOAD_UPWARD_DYLIB
}
# Sparkle's documented inside-out signing order, relative to Versions/<v>/.
# Downloader.xpc keeps its own entitlements.
NESTED_CODE = (
    ("XPCServices/Installer.xpc", False),
    ("XPCServices/Downloader.xpc", True),
    ("Autoupdate", False),
    ("Updater.app", False),
)
SU_KEYS = (
    "SUFeedURL",
    "SUPublicEDKey",
    "SUVerifyUpdateBeforeExtraction",
    "SURequireSignedFeed",
    "SUSignedFeedFailureExpirationInterval",
    "SUAllowsPackageUpdates",
    "SURequireFeedBundleIdentifier",
    "SUEnableAutomaticChecks",
    "SUScheduledCheckInterval",
    "SUAllowsAutomaticUpdates",
    "SUEnableInstallerLauncherService",
    "SUEnableDownloaderService",
    "TangentUpdateChannel",
)


class SparkleError(Exception):
    pass


# ---------------------------------------------------------------- Mach-O ----


def _thin_dylibs(data, offset):
    magic = data[offset:offset + 4]
    if magic == b"\xcf\xfa\xed\xfe":
        header, endian = 32, "<"
    elif magic == b"\xce\xfa\xed\xfe":
        header, endian = 28, "<"
    else:
        raise SparkleError("not a thin little-endian Mach-O slice")
    cputype, _, _, ncmds, _ = struct.unpack_from(endian + "iiiII", data, offset + 4)
    cursor = offset + header
    names = []
    for _ in range(ncmds):
        cmd, size = struct.unpack_from(endian + "II", data, cursor)
        if size < 8 or cursor + size > len(data):
            raise SparkleError("truncated Mach-O load command")
        if cmd in DYLIB_COMMANDS:
            (name_offset,) = struct.unpack_from(endian + "I", data, cursor + 8)
            raw = data[cursor + name_offset:cursor + size]
            names.append(raw.split(b"\0", 1)[0].decode("utf-8", "replace"))
        cursor += size
    return cputype & 0xFFFFFFFF, names


def macho_info(path):
    """Returns {cputype: [linked dylib paths]} or None for a non-Mach-O file."""
    with open(path, "rb") as handle:
        magic = handle.read(4)
    if magic not in MACHO_MAGICS:
        return None
    data = Path(path).read_bytes()
    if magic in (b"\xca\xfe\xba\xbe", b"\xca\xfe\xba\xbf"):
        wide = magic == b"\xca\xfe\xba\xbf"
        (count,) = struct.unpack_from(">I", data, 4)
        # 0xcafebabe is also a Java class file; real fat headers are small.
        if count == 0 or count > 16:
            return None
        slices = {}
        cursor = 8
        for _ in range(count):
            if wide:
                _, _, slice_offset, _, _, _ = struct.unpack_from(">iiQQII", data, cursor)
                cursor += 32
            else:
                _, _, slice_offset, _, _ = struct.unpack_from(">iiIII", data, cursor)
                cursor += 20
            cputype, names = _thin_dylibs(data, slice_offset)
            slices[cputype] = names
        return slices
    if magic in (b"\xcf\xfa\xed\xfe", b"\xce\xfa\xed\xfe"):
        cputype, names = _thin_dylibs(data, 0)
        return {cputype: names}
    return None


def iter_macho(root):
    for path in sorted(Path(root).rglob("*")):
        if path.is_symlink() or not path.is_file():
            continue
        info = macho_info(path)
        if info is not None:
            yield path, info


# --------------------------------------------------------------- framework --


def tree_digest(framework):
    """Order-independent SHA-256 of names, modes, symlink targets and bytes."""
    root = Path(framework)
    digest = hashlib.sha256()
    for path in sorted(root.rglob("*"), key=lambda p: p.relative_to(root).as_posix()):
        relative = path.relative_to(root).as_posix()
        if path.is_symlink():
            record = f"L {relative} -> {os.readlink(path)}"
        elif path.is_dir():
            record = f"D {relative}"
        else:
            executable = "x" if os.access(path, os.X_OK) else "-"
            content = hashlib.sha256(path.read_bytes()).hexdigest()
            record = f"F {relative} {executable} {content}"
        digest.update(record.encode("utf-8") + b"\n")
    return digest.hexdigest()


def framework_version_dir(framework):
    current = Path(framework) / "Versions" / "Current"
    if not current.is_symlink():
        raise SparkleError(f"{framework}: Versions/Current is not a symlink")
    target = os.readlink(current)
    if "/" in target or target in ("", ".", ".."):
        raise SparkleError(f"{framework}: Versions/Current points outside Versions")
    return Path(framework) / "Versions" / target


def check_framework_shape(framework, arch):
    framework = Path(framework)
    if framework.name != FRAMEWORK_NAME or not framework.is_dir():
        raise SparkleError(f"{framework}: expected a {FRAMEWORK_NAME} directory")
    for link in [framework, *framework.rglob("*")]:
        if link.is_symlink():
            target = os.readlink(link)
            resolved = (link.parent / target).resolve()
            if os.path.isabs(target) or not resolved.is_relative_to(framework.resolve()):
                raise SparkleError(f"{link}: symlink escapes the framework ({target})")
    version_dir = framework_version_dir(framework)
    info_path = version_dir / "Resources" / "Info.plist"
    if not info_path.is_file():
        raise SparkleError(f"{framework}: missing Resources/Info.plist")
    info = plistlib.loads(info_path.read_bytes())
    if info.get("CFBundleIdentifier") != SPARKLE_BUNDLE_ID:
        raise SparkleError(
            f"{framework}: bundle id {info.get('CFBundleIdentifier')!r}, "
            f"expected {SPARKLE_BUNDLE_ID}")
    if info.get("CFBundleShortVersionString") != SPARKLE_VERSION:
        raise SparkleError(
            f"{framework}: version {info.get('CFBundleShortVersionString')!r}, "
            f"expected the reviewed Sparkle {SPARKLE_VERSION}")
    binary = version_dir / "Sparkle"
    if macho_info(binary) is None:
        raise SparkleError(f"{framework}: Sparkle binary is missing or not Mach-O")
    wanted = CPU_TYPES[arch]
    scanned = 0
    for path, slices in iter_macho(framework):
        scanned += 1
        if wanted not in slices:
            raise SparkleError(f"{path}: has no {arch} slice")
        for names in slices.values():
            for name in names:
                if "/WebKit.framework/" in name:
                    raise SparkleError(
                        f"{path}: links WebKit ({name}); build Sparkle with "
                        "SPARKLE_BUILD_UI_BITS=0 (docs/releases.md)")
    if scanned == 0:
        raise SparkleError(f"{framework}: contains no Mach-O code")
    return info


def check_framework(framework, sha256, arch):
    if not sha256 or len(sha256) != 64:
        raise SparkleError("a 64-hex-digit operator-verified tree SHA-256 is required")
    check_framework_shape(framework, arch)
    actual = tree_digest(framework)
    if actual != sha256.lower():
        raise SparkleError(
            f"{framework}: tree digest {actual} does not match the operator-"
            f"verified {sha256.lower()}")


# --------------------------------------------------------------------- app --


def outer_info_path(app):
    return Path(app) / "Contents" / "Info.plist"


def read_plist(path):
    raw = Path(path).read_bytes()
    fmt = plistlib.FMT_BINARY if raw.startswith(b"bplist") else plistlib.FMT_XML
    return plistlib.loads(raw), fmt


def validate_feed_and_key(feed_url, public_ed_key):
    if not feed_url.startswith("https://") or len(feed_url) <= len("https://"):
        raise SparkleError(f"feed URL must be HTTPS: {feed_url!r}")
    try:
        key = base64.b64decode(public_ed_key, validate=True)
    except ValueError as error:
        raise SparkleError(f"public EdDSA key is not base64: {error}") from None
    if len(key) != 32:
        raise SparkleError(
            f"public EdDSA key decodes to {len(key)} bytes; Ed25519 needs 32. "
            "Ship only the public key from generate_keys -p.")


def validate_channel(bundle_id, channel, arch, feed):
    identities = {"nightly": "place.tangent.browser.nightly", "stable": "place.tangent.browser"}
    if channel not in identities or bundle_id != identities[channel] or arch != "arm64":
        raise SparkleError("channel, bundle identifier and architecture must agree")
    if feed != f"https://updates.tangent.place/macos/{channel}/{arch}/appcast.xml":
        raise SparkleError("feed must match the installed channel")


def stage(framework, sha256, app, feed_url, public_ed_key, channel, arch):
    check_framework(framework, sha256, arch)
    validate_feed_and_key(feed_url, public_ed_key)
    if not channel:
        raise SparkleError("--channel is required for the visible channel label")
    app = Path(app)
    info_path = outer_info_path(app)
    if not info_path.is_file():
        raise SparkleError(f"{app}: missing Contents/Info.plist")
    info, fmt = read_plist(info_path)
    if info.get("CFBundleIdentifier", "").endswith(".dev"):
        raise SparkleError("Dev builds never carry an updater")
    validate_channel(info.get("CFBundleIdentifier"), channel, arch, feed_url)
    present = [key for key in SU_KEYS if key in info]
    if present:
        raise SparkleError(f"{info_path}: already has updater keys {present}")
    destination = app / "Contents" / "Frameworks" / FRAMEWORK_NAME
    if destination.exists() or destination.is_symlink():
        raise SparkleError(f"{destination}: already staged")
    destination.parent.mkdir(parents=True, exist_ok=True)
    temporary = destination.with_name(f".{FRAMEWORK_NAME}.tmp.{os.getpid()}")
    try:
        shutil.copytree(framework, temporary, symlinks=True)
        if tree_digest(temporary) != sha256.lower():
            raise SparkleError("staged copy differs from the verified framework")
        temporary.rename(destination)
    finally:
        if temporary.exists():
            shutil.rmtree(temporary)
    info.update({
        "SUFeedURL": feed_url,
        "SUPublicEDKey": public_ed_key,
        "SUVerifyUpdateBeforeExtraction": True,
        "SURequireSignedFeed": True,
        # Keep rejecting unsigned feeds even after prolonged signing failures.
        "SUSignedFeedFailureExpirationInterval": 0,
        "SUAllowsPackageUpdates": False,
        "SURequireFeedBundleIdentifier": True,
        "SUEnableAutomaticChecks": True,
        "SUScheduledCheckInterval": SCHEDULED_CHECK_INTERVAL,
        "SUAllowsAutomaticUpdates": True,
        # Tangent is not sandboxed: no XPC installer/downloader indirection.
        "SUEnableInstallerLauncherService": False,
        "SUEnableDownloaderService": False,
        "TangentUpdateChannel": channel,
    })
    info_path.write_bytes(plistlib.dumps(info, fmt=fmt, sort_keys=False))
    print(f"Staged Sparkle {SPARKLE_VERSION} into {destination}")


def staged_framework(app):
    return Path(app) / "Contents" / "Frameworks" / FRAMEWORK_NAME


def sign_plan(app, identity):
    framework = staged_framework(app)
    if not framework.is_dir():
        raise SparkleError(f"{framework}: nothing staged to sign")
    if not identity:
        raise SparkleError("a Developer ID identity is required")
    version_dir = framework_version_dir(framework)
    base = ["codesign", "--force", "--sign", identity, "--options", "runtime",
            "--timestamp"]
    plan = []
    for relative, keep_entitlements in NESTED_CODE:
        path = version_dir / relative
        if path.exists():
            extra = ["--preserve-metadata=entitlements"] if keep_entitlements else []
            plan.append(base + extra + [str(path)])
    plan.append(base + [str(framework)])
    return plan


def run(command):
    return subprocess.run(command, check=True, capture_output=True, text=True)


def sign(app, identity, dry_run, runner=run):
    plan = sign_plan(app, identity)
    if dry_run:
        print(json.dumps(plan, indent=1))
        return plan
    for command in plan:
        runner(command)
    for command in plan:
        runner(["codesign", "--verify", "--strict", "--verbose=2", command[-1]])
    print(f"Signed {len(plan)} Sparkle code object(s) inside out")
    return plan


def team_identifier(path, runner):
    result = runner(["codesign", "-dv", "--verbose=4", str(path)])
    text = (result.stdout or "") + (result.stderr or "")
    for line in text.splitlines():
        if line.startswith("TeamIdentifier="):
            team = line.split("=", 1)[1].strip()
            if team and team != "not set":
                return team
    raise SparkleError(f"{path}: has no Developer ID team identifier")


def verify(app, signed, arch, expect_absent, runner=run):
    app = Path(app)
    info, _ = read_plist(outer_info_path(app))
    framework = staged_framework(app)
    copies = [path for path in app.rglob(FRAMEWORK_NAME) if path.is_dir()]

    if expect_absent:
        present = [key for key in SU_KEYS if key in info]
        if copies or present:
            raise SparkleError(
                f"unopted package carries Sparkle: frameworks={copies} keys={present}")
        print("Verified: no Sparkle framework and no updater keys")
        return

    if copies != [framework]:
        raise SparkleError(
            f"Sparkle must exist once, in the outer Contents/Frameworks; found {copies}")
    framework_info = check_framework_shape(framework, arch)
    if framework_info.get("CFBundleVersion") is None:
        raise SparkleError("Sparkle lost its own CFBundleVersion")

    validate_feed_and_key(info.get("SUFeedURL", ""), info.get("SUPublicEDKey", ""))
    validate_channel(info.get("CFBundleIdentifier"), info.get("TangentUpdateChannel"), arch, info.get("SUFeedURL"))
    if info.get("SUSignedFeedFailureExpirationInterval") != 0 or info.get("SUAllowsPackageUpdates") is not False:
        raise SparkleError("insecure feed fallback or package installation policy")
    for key in ("SUVerifyUpdateBeforeExtraction", "SURequireSignedFeed",
                "SURequireFeedBundleIdentifier", "SUEnableAutomaticChecks"):
        if info.get(key) is not True:
            raise SparkleError(f"outer Info.plist {key} must be true")
    if info.get("SUScheduledCheckInterval") != SCHEDULED_CHECK_INTERVAL:
        raise SparkleError("outer Info.plist SUScheduledCheckInterval drifted")
    if not info.get("TangentUpdateChannel"):
        raise SparkleError("outer Info.plist lacks TangentUpdateChannel")

    # Runtime-only: nothing outside Sparkle may name it as a load command, so
    # helpers and the shared Chromium framework can never load it.
    for path, slices in iter_macho(app):
        if path.is_relative_to(framework):
            continue
        for names in slices.values():
            if any(f"/{FRAMEWORK_NAME}/" in name for name in names):
                raise SparkleError(f"{path}: links Sparkle; it must be dlopened")

    if signed:
        outer_team = team_identifier(app, runner)
        for command in sign_plan(app, "verify-only"):
            target = command[-1]
            runner(["codesign", "--verify", "--strict", "--verbose=2", target])
            team = team_identifier(target, runner)
            if team != outer_team:
                raise SparkleError(
                    f"{target}: team {team} differs from the app's {outer_team}")
    print(f"Verified Sparkle {SPARKLE_VERSION} staging"
          + (" and signatures" if signed else ""))


def main(argv=None):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    sub = parser.add_subparsers(dest="command", required=True)
    digest_parser = sub.add_parser("digest")
    digest_parser.add_argument("framework", type=Path)
    for name in ("check-framework", "stage"):
        p = sub.add_parser(name)
        p.add_argument("--framework", type=Path, required=True)
        p.add_argument("--sha256", required=True)
        p.add_argument("--arch", choices=sorted(CPU_TYPES), default="arm64")
        if name == "stage":
            p.add_argument("--app", type=Path, required=True)
            p.add_argument("--feed-url", required=True)
            p.add_argument("--public-ed-key", required=True)
            p.add_argument("--channel", required=True)
    sign_parser = sub.add_parser("sign")
    sign_parser.add_argument("--app", type=Path, required=True)
    sign_parser.add_argument("--identity", required=True)
    sign_parser.add_argument("--dry-run", action="store_true")
    verify_parser = sub.add_parser("verify")
    verify_parser.add_argument("--app", type=Path, required=True)
    verify_parser.add_argument("--signed", action="store_true")
    verify_parser.add_argument("--expect-absent", action="store_true")
    verify_parser.add_argument("--arch", choices=sorted(CPU_TYPES), default="arm64")
    args = parser.parse_args(argv)

    try:
        if args.command == "digest":
            check_framework_shape(args.framework, "arm64")
            print(tree_digest(args.framework))
        elif args.command == "check-framework":
            check_framework(args.framework, args.sha256, args.arch)
            print(f"Verified operator-supplied Sparkle {SPARKLE_VERSION}")
        elif args.command == "stage":
            stage(args.framework, args.sha256, args.app, args.feed_url,
                  args.public_ed_key, args.channel, args.arch)
        elif args.command == "sign":
            sign(args.app, args.identity, args.dry_run)
        elif args.command == "verify":
            verify(args.app, args.signed, args.arch, args.expect_absent)
    except (SparkleError, subprocess.CalledProcessError) as error:
        print(f"ERROR: stage-sparkle: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
