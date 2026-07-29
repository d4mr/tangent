#!/usr/bin/env python3
"""The single authority for Tangent's product version (docs/releases.md).

Tangent's user-facing version is deliberately independent of the Chromium pin
in `chrome/VERSION`: we ship several Tangent releases per Chromium bump, so a
version derived from upstream would either stall or lie. The authority is the
`TANGENT_VERSION` file at the repo root, and this script is the ONE gateway
through which every consumer reads it -- the About box, `CFBundleVersion`, the
GN args, the release manifest, and the updater.

That matters more than it looks. A version number that is transcribed by hand
into four places is four places that can disagree, and the failure mode is not
cosmetic: the updater compares versions to decide whether to ship a user a new
build. A build whose `CFBundleVersion` went BACKWARDS is a build the updater
will refuse to replace, on every machine, silently. So:

  * `CFBundleVersion` is DERIVED here, never authored. It is the version triple
    packed into one integer, so it is monotonic exactly when the version is,
    and there is no separate counter to drift.
  * Monotonicity is ENFORCED, not assumed (`--check`). The comparison is
    against the highest release tag in git, which is the only record of what
    was actually shipped.

Usage:
  tangent-version.py                  # 0.1.0
  tangent-version.py --bundle-version # 1000 (the CFBundleVersion integer)
  tangent-version.py --gn-args        # tangent_version="0.1.0" ...
  tangent-version.py --check          # exit 1 if malformed or not ahead of tags
  tangent-version.py --self-test      # verify the derivation's own properties
"""

import argparse
import re
import subprocess
import sys
from pathlib import Path

VERSION_FILE = "TANGENT_VERSION"

# MAJOR.MINOR.PATCH, no prefix, no suffix. Deliberately strict: a version with
# a "-beta" tail would need a total order to compare against, and channels are
# expressed as separate bundle IDs rather than as version suffixes.
VERSION_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)$")

# Field widths for the packed CFBundleVersion. MINOR and PATCH are capped at
# 999; overflowing either would silently carry into the next field and break
# monotonicity, so `parse` rejects it rather than producing a wrong integer.
FIELD_MAX = 999


def repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


def read_version(root: Path | None = None) -> tuple[int, int, int]:
    root = root or repo_root()
    path = root / VERSION_FILE
    if not path.is_file():
        sys.exit(f"ERROR: {VERSION_FILE} not found at {path}")
    return parse(path.read_text().strip())


def parse(text: str) -> tuple[int, int, int]:
    match = VERSION_RE.match(text)
    if not match:
        sys.exit(
            f"ERROR: version {text!r} is not MAJOR.MINOR.PATCH. Channels are "
            f"separate bundle IDs, not version suffixes."
        )
    triple = tuple(int(part) for part in match.groups())
    if triple[1] > FIELD_MAX or triple[2] > FIELD_MAX:
        sys.exit(
            f"ERROR: version {text} overflows the packed CFBundleVersion "
            f"(MINOR and PATCH cap at {FIELD_MAX}). Bump MAJOR instead — a "
            f"silent carry here would make the updater compare wrongly."
        )
    return triple


def bundle_version(triple: tuple[int, int, int]) -> int:
    """The CFBundleVersion integer. Strictly increasing in the version order,
    which is the property the updater depends on."""
    major, minor, patch = triple
    return major * 1_000_000 + minor * 1_000 + patch


def released_versions(root: Path) -> list[tuple[int, int, int]]:
    """Every version git records as released. Tags are the only durable record
    of what actually shipped; the working tree is not evidence."""
    try:
        out = subprocess.run(
            ["git", "-C", str(root), "tag", "--list", "v*"],
            capture_output=True, text=True, check=True,
        ).stdout
    except (subprocess.CalledProcessError, FileNotFoundError):
        return []
    found = []
    for line in out.split():
        match = VERSION_RE.match(line.lstrip("v"))
        if match:
            found.append(tuple(int(part) for part in match.groups()))
    return found


def check(root: Path) -> int:
    triple = read_version(root)
    released = released_versions(root)
    if released:
        highest = max(released)
        if triple <= highest:
            version = ".".join(str(part) for part in triple)
            shipped = ".".join(str(part) for part in highest)
            print(
                f"ERROR: {VERSION_FILE} is {version}, which is not ahead of the "
                f"highest released tag v{shipped}.\n"
                f"       Releasing it would hand the updater a version that does "
                f"not increase, and every installed copy would refuse the "
                f"update — silently.",
                file=sys.stderr,
            )
            return 1
    print(f"OK: {'.'.join(str(p) for p in triple)} "
          f"(CFBundleVersion {bundle_version(triple)})")
    return 0


def self_test() -> int:
    """The derivation has exactly one property worth proving: it preserves
    order. Assert it directly rather than trusting the arithmetic by eye."""
    ordered = [
        (0, 0, 1), (0, 0, 2), (0, 0, 999),
        (0, 1, 0), (0, 1, 1), (0, 999, 999),
        (1, 0, 0), (1, 0, 1), (2, 0, 0), (10, 20, 30),
    ]
    for lower, higher in zip(ordered, ordered[1:]):
        assert lower < higher, (lower, higher)
        if bundle_version(lower) >= bundle_version(higher):
            print(
                f"FAIL: {lower} -> {bundle_version(lower)} does not sort below "
                f"{higher} -> {bundle_version(higher)}",
                file=sys.stderr,
            )
            return 1
    # A packed value must round-trip its fields; a carry would break that.
    for triple in ordered:
        packed = bundle_version(triple)
        unpacked = (packed // 1_000_000, packed // 1_000 % 1_000, packed % 1_000)
        if unpacked != triple:
            print(f"FAIL: {triple} packed to {packed} unpacks as {unpacked}",
                  file=sys.stderr)
            return 1
    print(f"OK: {len(ordered)} versions preserve order and round-trip")
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--bundle-version", action="store_true",
                       help="print the derived CFBundleVersion integer")
    group.add_argument("--gn-args", action="store_true",
                       help="print the GN args a release build needs")
    group.add_argument("--check", action="store_true",
                       help="validate format and monotonicity against git tags")
    group.add_argument("--self-test", action="store_true",
                       help="verify the CFBundleVersion derivation's properties")
    args = parser.parse_args()

    if args.self_test:
        return self_test()

    root = repo_root()
    if args.check:
        return check(root)

    triple = read_version(root)
    version = ".".join(str(part) for part in triple)
    if args.bundle_version:
        print(bundle_version(triple))
    elif args.gn_args:
        print(f'tangent_version = "{version}"')
        print(f"tangent_bundle_version = {bundle_version(triple)}")
    else:
        print(version)
    return 0


if __name__ == "__main__":
    sys.exit(main())
