#!/usr/bin/env python3
"""The single authority for Tangent's product version (docs/releases.md).

Tangent's user-facing version is deliberately independent of the Chromium pin
in `chrome/VERSION`: we ship several Tangent releases per Chromium bump, so a
version derived from upstream would either stall or lie. The authority is the
`TANGENT_VERSION` file at the repo root, and this script is the ONE gateway
through which every consumer reads it -- the About box, `CFBundleVersion`, the
GN args, the release manifest, and the updater.

A version number transcribed by hand into four places can disagree with itself,
and that breaks updates: the updater compares build numbers to decide whether to ship a user a
new build. A build whose `CFBundleVersion` went BACKWARDS is a build the
updater will refuse to replace, on every machine, silently. So there are two
facts, and neither is derived from the other:

  * The VERSION is what people read. It is authored in `TANGENT_VERSION`, and
    every release raises it, on either channel: MINOR when it brings something
    new, PATCH when it only fixes. MAJOR stays 0 until 1.0. A Stable release has the version of its commit, so the
    numbers of Stable have gaps.
  * The BUILD is what the updater compares. It is `CFBundleVersion`, DERIVED
    here and never authored: the minute the packaged commit was made, in UTC,
    as YYYYMMDDHHMM. A commit made later has a higher build, and a Stable
    and a Nightly made from one commit carry the same build. It is the commit's
    date and not the time of packaging, so packaging an old commit again never
    makes it look newer.
  * Both are ENFORCED per channel, not assumed (`--check`). The release gateway
    supplies the last version and the highest build that the channel record
    names. A release must raise both. Local release tags are an additional
    consistency receipt, never assumed complete.

Git doesn't promise that a later commit carries a later date: the clock of
the machine that made it decides. A commit dated too early fails `--check`,
because its build doesn't exceed the channel's highest. A commit dated ahead
of the packaging machine's clock is refused here. Once issued, its build
would stay the channel's highest until the calendar caught up, and every
commit made in between would be refused.

Usage:
  tangent-version.py                  # 0.1.0
  tangent-version.py --bundle-version # 202612181358 (the CFBundleVersion integer)
  tangent-version.py --gn-args        # tangent_version="0.1.0" ...
  tangent-version.py --check --channel stable --shipped 0.1.0 --shipped-build 202612181358
                                      # exit 1 unless this may follow that
  tangent-version.py --self-test      # verify the derivation's own properties
"""

import argparse
import contextlib
import io
import os
import re
import subprocess
import sys
import tempfile
import time
from datetime import datetime, timezone
from pathlib import Path

VERSION_FILE = "TANGENT_VERSION"

# MAJOR.MINOR.PATCH, no prefix, no suffix. Deliberately strict: a version with
# a "-beta" tail would need a total order to compare against, and channels are
# expressed as separate bundle IDs rather than as version suffixes.
VERSION_RE = re.compile(r"^(\d+)\.(\d+)\.(\d+)$")

# Each has its own record of what it issued, so each has its own rule.
CHANNELS = ("nightly", "stable")

# The build: the commit's minute in UTC. One zone for every machine, or a
# commit made further east would outrank a later one made further west.
BUILD_FORMAT = "%Y%m%d%H%M"

# How far, in seconds, a commit may be dated ahead of this machine's clock.
# Two machines never agree to the second.
CLOCK_TOLERANCE = 600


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
    return tuple(int(part) for part in match.groups())


def bundle_version(root: Path, now: float | None = None) -> int:
    """The CFBundleVersion integer: the minute the checked-out commit was
    made, in UTC. It is the committer date, which a rebase or an amended
    commit renews, and not the author date, which they keep. Uncommitted
    changes don't count, and the release gateway refuses them."""
    try:
        made = int(subprocess.run(
            ["git", "-C", str(root), "log", "-1", "--format=%ct"],
            capture_output=True, text=True, check=True,
        ).stdout.strip())
    except (subprocess.CalledProcessError, FileNotFoundError, ValueError) as error:
        raise RuntimeError(
            f"cannot read the date of the commit in {root}; the build number "
            "is unknown"
        ) from error

    if made > (time.time() if now is None else now) + CLOCK_TOLERANCE:
        raise RuntimeError(
            f"the commit in {root} is dated ahead of this machine's clock "
            f"({datetime.fromtimestamp(made, timezone.utc):%Y-%m-%d %H:%M} "
            "UTC). Its build would stay the channel's highest until then, "
            "and every commit made before then would be refused."
        )
    return int(datetime.fromtimestamp(made, timezone.utc).strftime(BUILD_FORMAT))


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


def text(triple: tuple[int, int, int]) -> str:
    return ".".join(str(part) for part in triple)


def check(
    root: Path,
    channel: str | None = None,
    shipped: tuple[int, int, int] | None = None,
    shipped_build: int | None = None,
) -> int:
    def refuse(message: str) -> int:
        print(f"ERROR: {message}", file=sys.stderr)
        return 1

    triple = read_version(root)
    try:
        released = released_versions(root)
        build = bundle_version(root)
    except RuntimeError as error:
        return refuse(str(error))

    if channel not in CHANNELS:
        return refuse(
            f"no channel was supplied (one of {', '.join(CHANNELS)}).\n"
            "       Each channel has its own rule for what may follow what."
        )
    if shipped is None or shipped_build is None:
        return refuse(
            "the last shipped version and build were not both supplied.\n"
            "       Monotonicity is unknown. Pass --shipped and --shipped-build "
            "from the record currently served for this channel; locally "
            "available tags cannot prove that release history is complete. "
            "Before the first release pass 0.0.0 and the build the channel "
            "was bootstrapped with."
        )

    # Tags name Stable releases.
    highest = max(released) if released else None
    if channel == "stable" and highest is not None and shipped != highest:
        return refuse(
            f"--shipped {text(shipped)} disagrees with the highest locally "
            f"available release tag v{text(highest)}.\n"
            "       Fetch the complete release tags and reconcile the served "
            "channel manifest before packaging."
        )
    if channel == "nightly" and highest is not None and triple <= highest:
        return refuse(
            f"{VERSION_FILE} is {text(triple)}, and v{text(highest)} is "
            "already released.\n"
            f"       Raise {VERSION_FILE} for this release."
        )

    if triple <= shipped:
        return refuse(
            f"{VERSION_FILE} is {text(triple)}, which is not ahead of the "
            f"last shipped version {text(shipped)}.\n"
            + ("       A release that keeps its version can't be told from "
               "the one before it. Raise MINOR for something new, PATCH for "
               "fixes only."
               if triple == shipped else
               "       A channel never goes back to an earlier version.")
        )
    if build <= shipped_build:
        return refuse(
            f"this commit is build {build}, which is not ahead of the "
            f"channel's highest build {shipped_build}.\n"
            "       Releasing it would hand the updater a build that does "
            "not increase, and every installed copy would refuse the "
            "update — silently. A commit made in a later minute than the "
            "one last released has a higher build."
        )
    print(f"OK: {channel} {text(triple)} (CFBundleVersion {build}; ahead of "
          f"{text(shipped)}, build {shipped_build})")
    return 0


def self_test() -> int:
    """Prove the derivation and the fail-closed gateway of each channel."""
    def commit(root: Path, message: str, made: str) -> None:
        subprocess.run(
            ["git", "-C", str(root), "-c", "user.name=Tangent Self-Test",
             "-c", "user.email=self-test@invalid", "-c", "commit.gpgsign=false",
             "commit", "-q", "--allow-empty", "-m", message],
            check=True,
            # The author date is far from every committer date used here, so
            # a build read from it can't pass.
            env={**os.environ, "GIT_COMMITTER_DATE": made,
                 "GIT_AUTHOR_DATE": "2001-02-03T04:05:06+00:00"},
        )

    def refused(root: Path, now: float | None = None) -> bool:
        try:
            bundle_version(root, now)
        except RuntimeError:
            return True
        return False

    with tempfile.TemporaryDirectory(prefix="tangent-version-self-test.") as raw:
        root = Path(raw) / "source"
        root.mkdir()
        (root / VERSION_FILE).write_text("0.2.0\n", encoding="utf-8")
        subprocess.run(["git", "init", "-q", str(root)], check=True)
        subprocess.run(["git", "-C", str(root), "add", VERSION_FILE], check=True)

        # The build is the commit's minute in UTC, whatever zone the commit
        # was made in and whatever zone this machine is in.
        for made, expected in (
            ("2026-01-01T05:31:00+05:30", 202601010001),
            ("2025-12-31T16:02:30-08:00", 202601010002),
            ("2026-01-01T00:03:59+00:00", 202601010003),
        ):
            commit(root, f"commit made {made}", made)
            if bundle_version(root) != expected:
                print(f"FAIL: the commit made {made} is build "
                      f"{bundle_version(root)}, not {expected}", file=sys.stderr)
                return 1
        head = 202601010003
        (root / "uncommitted").write_text("x", encoding="utf-8")
        if bundle_version(root) != head:
            print("FAIL: an uncommitted file changed the build", file=sys.stderr)
            return 1

        # A commit may be a little ahead of this machine's clock, not more.
        made = datetime(2026, 1, 1, 0, 3, 59, tzinfo=timezone.utc).timestamp()
        if refused(root, made - CLOCK_TOLERANCE) or not refused(
                root, made - CLOCK_TOLERANCE - 1):
            print("FAIL: the limit for a commit dated ahead of the clock is "
                  f"not {CLOCK_TOLERANCE} seconds", file=sys.stderr)
            return 1

        # (name, channel, shipped version, shipped build, expected exit)
        cases = [
            ("no channel fails closed", None, (0, 1, 0), head - 1, 1),
            ("missing release history fails closed", "stable", None, head - 1, 1),
            ("missing highest build fails closed", "stable", (0, 1, 0), None, 1),
            ("Stable ahead in version and build passes", "stable", (0, 1, 0), head - 1, 0),
            ("Stable with an unchanged version fails", "stable", (0, 2, 0), head - 1, 1),
            ("Stable with an unchanged build fails", "stable", (0, 1, 0), head, 1),
            ("Nightly ahead in version and build passes", "nightly", (0, 1, 9), head - 1, 0),
            ("Nightly with an unchanged version fails", "nightly", (0, 2, 0), head - 1, 1),
            ("Nightly with an unchanged build fails", "nightly", (0, 1, 0), head, 1),
            ("Nightly with a build behind fails", "nightly", (0, 1, 0), head + 1, 1),
            ("Nightly behind its last version fails", "nightly", (0, 3, 0), head - 1, 1),
            ("a first release passes", "nightly", (0, 0, 0), 0, 0),
        ]
        # Tags name Stable releases.
        tag_cases = [
            ("matching tag and shipped receipt pass", "stable", (0, 1, 0), head - 1, 0),
            ("tag and shipped receipt disagreement fails", "stable", (0, 1, 1), head - 1, 1),
            ("tags alone never prove complete history", "stable", None, head - 1, 1),
            ("Nightly ahead of the released version passes", "nightly", (0, 1, 0), head - 1, 0),
        ]
        # After v0.2.0 the version file is one release behind.
        late_cases = [
            ("Nightly that still names a released version fails", "nightly", (0, 1, 0), head - 1, 1),
        ]
        for group, tag in ((cases, None), (tag_cases, "v0.1.0"), (late_cases, "v0.2.0")):
            if tag:
                subprocess.run(["git", "-C", str(root), "tag", tag], check=True)
            for name, channel, shipped, shipped_build, expected in group:
                output = io.StringIO()
                with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
                    actual = check(root, channel, shipped, shipped_build)
                if actual != expected:
                    print(
                        f"FAIL: {name}: expected exit {expected}, got {actual}: "
                        f"{output.getvalue().strip()}",
                        file=sys.stderr,
                    )
                    return 1

        # The build needs the packaged commit only, not the history behind it.
        shallow = Path(raw) / "shallow"
        subprocess.run(
            ["git", "clone", "-q", "--depth", "1", root.as_uri(), str(shallow)],
            check=True,
        )
        if bundle_version(shallow) != head:
            print(f"FAIL: a shallow clone is build {bundle_version(shallow)}, "
                  f"not {head}", file=sys.stderr)
            return 1

        # Two commits of one minute are one build, so only one can be released.
        commit(root, "same minute", "2026-01-01T00:03:01+00:00")
        if bundle_version(root) != head:
            print("FAIL: a second commit of one minute is another build",
                  file=sys.stderr)
            return 1

        # A commit from a machine whose clock ran ahead never gets a build.
        commit(root, "from the future", "2099-01-01T00:00:00+00:00")
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            actual = check(root, "nightly", (0, 2, 0), 0)
        if actual != 1 or "ahead of this machine's clock" not in output.getvalue():
            print("FAIL: the gateway accepted a commit dated in 2099",
                  file=sys.stderr)
            return 1

    print(
        "OK: the build is the commit's minute in UTC, a commit dated ahead of "
        "the clock is refused; "
        f"{len(cases) + len(tag_cases) + len(late_cases)} channel gateway fixtures fire"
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
    parser.add_argument("--channel", choices=CHANNELS,
                        help="the channel this commit is to be released on")
    parser.add_argument(
        "--shipped",
        help="last version served by this channel's authoritative record",
    )
    parser.add_argument(
        "--shipped-build", type=int,
        help="highest build that this channel's authoritative record names",
    )
    args = parser.parse_args()

    comparators = (args.channel, args.shipped, args.shipped_build)
    if args.self_test:
        if any(value is not None for value in comparators):
            parser.error("--self-test takes no channel or shipped release")
        return self_test()
    if any(value is not None for value in comparators) and not args.check:
        parser.error("--channel, --shipped and --shipped-build are only valid with --check")

    root = repo_root()
    if args.check:
        return check(root, args.channel,
                     parse(args.shipped) if args.shipped else None,
                     args.shipped_build)

    version = text(read_version(root))
    if args.bundle_version or args.gn_args:
        try:
            build = bundle_version(root)
        except RuntimeError as error:
            sys.exit(f"ERROR: {error}")
    if args.bundle_version:
        print(build)
    elif args.gn_args:
        print(f'tangent_version = "{version}"')
        print(f"tangent_bundle_version = {build}")
    else:
        print(version)
    return 0


if __name__ == "__main__":
    sys.exit(main())
