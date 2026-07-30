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
  * Monotonicity is ENFORCED, not assumed (`--check`). The release gateway
    supplies the last version served by the channel manifest. Local release
    tags are an additional consistency receipt, never assumed complete.

Usage:
  tangent-version.py                  # 0.1.0
  tangent-version.py --bundle-version # 1000 (the CFBundleVersion integer)
  tangent-version.py --gn-args        # tangent_version="0.1.0" ...
  tangent-version.py --check --shipped 0.1.0
                                      # exit 1 unless the version increases
  tangent-version.py --self-test      # verify the derivation's own properties
"""

import argparse
import contextlib
import io
import re
import subprocess
import sys
import tempfile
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
    """Every locally available version git records as released.

    Tags are useful consistency receipts, but a shallow or --no-tags clone
    cannot prove it has the complete release history. The production gateway
    therefore supplies the last served manifest version independently.
    """
    try:
        out = subprocess.run(
            ["git", "-C", str(root), "tag", "--list", "v*"],
            capture_output=True, text=True, check=True,
        ).stdout
    except (subprocess.CalledProcessError, FileNotFoundError) as error:
        raise RuntimeError(
            f"cannot inspect release tags in {root}; monotonicity is unknown"
        ) from error
    found = []
    for line in out.split():
        match = VERSION_RE.match(line.lstrip("v"))
        if match:
            found.append(tuple(int(part) for part in match.groups()))
    return found


def check(
    root: Path,
    shipped: tuple[int, int, int] | None = None,
) -> int:
    triple = read_version(root)
    try:
        released = released_versions(root)
    except RuntimeError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1

    highest = max(released) if released else None
    if shipped is None:
        print(
            "ERROR: no last-shipped version was supplied.\n"
            "       Monotonicity is unknown. Pass --shipped with the currently "
            "served channel-manifest version; locally available tags cannot "
            "prove that release history is complete.",
            file=sys.stderr,
        )
        return 1
    elif highest is not None and shipped != highest:
        supplied = ".".join(str(part) for part in shipped)
        tagged = ".".join(str(part) for part in highest)
        print(
            f"ERROR: --shipped {supplied} disagrees with the highest locally "
            f"available release tag v{tagged}.\n"
            "       Fetch the complete release tags and reconcile the served "
            "channel manifest before packaging.",
            file=sys.stderr,
        )
        return 1

    if triple <= shipped:
        version = ".".join(str(part) for part in triple)
        shipped_text = ".".join(str(part) for part in shipped)
        print(
            f"ERROR: {VERSION_FILE} is {version}, which is not ahead of the "
            f"last shipped version {shipped_text}.\n"
            f"       Releasing it would hand the updater a version that does "
            f"not increase, and every installed copy would refuse the "
            f"update — silently.",
            file=sys.stderr,
        )
        return 1
    print(f"OK: {'.'.join(str(p) for p in triple)} "
          f"(CFBundleVersion {bundle_version(triple)}; ahead of "
          f"{'.'.join(str(p) for p in shipped)})")
    return 0


def self_test() -> int:
    """Prove packing and the fail-closed monotonicity gateway."""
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

    with tempfile.TemporaryDirectory(prefix="tangent-version-self-test.") as raw:
        root = Path(raw)
        (root / VERSION_FILE).write_text("0.2.0\n", encoding="utf-8")
        subprocess.run(["git", "init", "-q", str(root)], check=True)

        cases = [
            ("missing release history fails closed", None, 1),
            ("explicit older shipped version passes", (0, 1, 0), 0),
            ("unchanged shipped version fails", (0, 2, 0), 1),
        ]
        for name, shipped, expected in cases:
            output = io.StringIO()
            with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
                actual = check(root, shipped)
            if actual != expected:
                print(
                    f"FAIL: {name}: expected exit {expected}, got {actual}: "
                    f"{output.getvalue().strip()}",
                    file=sys.stderr,
                )
                return 1

        subprocess.run(
            ["git", "-C", str(root), "config", "user.name", "Tangent Self-Test"],
            check=True,
        )
        subprocess.run(
            ["git", "-C", str(root), "config", "user.email", "self-test@invalid"],
            check=True,
        )
        subprocess.run(["git", "-C", str(root), "add", VERSION_FILE], check=True)
        subprocess.run(
            ["git", "-C", str(root), "-c", "commit.gpgsign=false",
             "commit", "-qm", "fixture"],
            check=True,
        )
        subprocess.run(["git", "-C", str(root), "tag", "v0.1.0"], check=True)
        tag_cases = [
            ("matching tag and shipped receipt pass", (0, 1, 0), 0),
            ("tag and shipped receipt disagreement fails", (0, 1, 1), 1),
            ("tags alone never prove complete history", None, 1),
        ]
        for name, shipped, expected in tag_cases:
            output = io.StringIO()
            with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
                actual = check(root, shipped)
            if actual != expected:
                print(
                    f"FAIL: {name}: expected exit {expected}, got {actual}: "
                    f"{output.getvalue().strip()}",
                    file=sys.stderr,
                )
                return 1

    print(
        f"OK: {len(ordered)} versions preserve order and round-trip; "
        f"{len(cases) + len(tag_cases)} monotonicity gateway fixtures fire"
    )
    return 0


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--bundle-version", action="store_true",
                       help="print the derived CFBundleVersion integer")
    group.add_argument("--gn-args", action="store_true",
                       help="print the GN args a release build needs")
    group.add_argument("--check", action="store_true",
                       help="validate format and monotonicity")
    group.add_argument("--self-test", action="store_true",
                       help="verify derivation and monotonicity gates")
    parser.add_argument(
        "--shipped",
        help="last version served by this channel's authoritative manifest",
    )
    args = parser.parse_args()

    if args.self_test:
        if args.shipped:
            parser.error("--shipped cannot be combined with --self-test")
        return self_test()
    if args.shipped and not args.check:
        parser.error("--shipped is only valid with --check")

    root = repo_root()
    if args.check:
        return check(root, parse(args.shipped) if args.shipped else None)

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
