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
    on `main` it names the next Stable release. Raise it in the first commit
    after a Stable release. Every Nightly until then shows the same version.
  * The BUILD is what the updater compares. It is `CFBundleVersion`, DERIVED
    here and never authored: the number of commits in the history of the
    commit that is packaged. A later commit has a higher build, so a Nightly
    needs no change to any file, and a Stable and a Nightly made from one
    commit carry the same build.
  * Both are ENFORCED per channel, not assumed (`--check`). The release gateway
    supplies the last version and the highest build that the channel record
    names. Stable must raise the version. Nightly may keep it. Both must raise
    the build. Local release tags are an additional consistency receipt, never
    assumed complete.

A history that was shortened (a shallow clone) or rewritten counts fewer
commits. The first is refused here. The second fails `--check`, because the
build no longer exceeds the channel's highest.

Usage:
  tangent-version.py                  # 0.1.0
  tangent-version.py --bundle-version # 1706 (the CFBundleVersion integer)
  tangent-version.py --gn-args        # tangent_version="0.1.0" ...
  tangent-version.py --check --channel stable --shipped 0.1.0 --shipped-build 1706
                                      # exit 1 unless this may follow that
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

# Each has its own record of what it issued, so each has its own rule.
CHANNELS = ("nightly", "stable")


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


def bundle_version(root: Path) -> int:
    """The CFBundleVersion integer: how many commits lead to the one checked
    out. It rises with every commit, which is the property the updater
    depends on. Uncommitted changes don't count, and the release gateway
    refuses them."""
    def git(*arguments: str) -> str:
        try:
            return subprocess.run(
                ["git", "-C", str(root), *arguments],
                capture_output=True, text=True, check=True,
            ).stdout.strip()
        except (subprocess.CalledProcessError, FileNotFoundError) as error:
            raise RuntimeError(
                f"cannot count the commits in {root}; the build number is unknown"
            ) from error

    if git("rev-parse", "--is-shallow-repository") != "false":
        raise RuntimeError(
            f"{root} is a shallow clone. It counts fewer commits than the "
            "full history, so its build number would be too low."
        )
    return int(git("rev-list", "--count", "HEAD"))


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
            f"       {VERSION_FILE} names the next Stable release. Raise it "
            "in the first commit after a release."
        )

    if triple < shipped or (channel == "stable" and triple == shipped):
        return refuse(
            f"{VERSION_FILE} is {text(triple)}, which is not ahead of the "
            f"last shipped version {text(shipped)}.\n"
            + ("       A Stable release that keeps its version can't be told "
               "from the one before it."
               if triple == shipped else
               "       A channel never goes back to an earlier version.")
        )
    if build <= shipped_build:
        return refuse(
            f"this commit is build {build}, which is not ahead of the "
            f"channel's highest build {shipped_build}.\n"
            "       Releasing it would hand the updater a build that does "
            "not increase, and every installed copy would refuse the "
            "update — silently. A commit after the one last released has a "
            "higher build."
        )
    print(f"OK: {channel} {text(triple)} (CFBundleVersion {build}; ahead of "
          f"{text(shipped)}, build {shipped_build})")
    return 0


def self_test() -> int:
    """Prove the derivation and the fail-closed gateway of each channel."""
    def commit(root: Path, message: str) -> None:
        subprocess.run(
            ["git", "-C", str(root), "-c", "user.name=Tangent Self-Test",
             "-c", "user.email=self-test@invalid", "-c", "commit.gpgsign=false",
             "commit", "-q", "--allow-empty", "-m", message],
            check=True,
        )

    with tempfile.TemporaryDirectory(prefix="tangent-version-self-test.") as raw:
        root = Path(raw) / "source"
        root.mkdir()
        (root / VERSION_FILE).write_text("0.2.0\n", encoding="utf-8")
        subprocess.run(["git", "init", "-q", str(root)], check=True)
        subprocess.run(["git", "-C", str(root), "add", VERSION_FILE], check=True)

        # Every commit raises the build by one, and nothing else does.
        for expected in (1, 2, 3):
            commit(root, f"commit {expected}")
            if bundle_version(root) != expected:
                print(f"FAIL: commit {expected} is build {bundle_version(root)}",
                      file=sys.stderr)
                return 1
        (root / "uncommitted").write_text("x", encoding="utf-8")
        if bundle_version(root) != 3:
            print("FAIL: an uncommitted file changed the build", file=sys.stderr)
            return 1

        # (name, channel, shipped version, shipped build, expected exit)
        cases = [
            ("no channel fails closed", None, (0, 1, 0), 2, 1),
            ("missing release history fails closed", "stable", None, 2, 1),
            ("missing highest build fails closed", "stable", (0, 1, 0), None, 1),
            ("Stable ahead in version and build passes", "stable", (0, 1, 0), 2, 0),
            ("Stable with an unchanged version fails", "stable", (0, 2, 0), 2, 1),
            ("Stable with an unchanged build fails", "stable", (0, 1, 0), 3, 1),
            ("Nightly with an unchanged version passes", "nightly", (0, 2, 0), 2, 0),
            ("Nightly with an unchanged build fails", "nightly", (0, 2, 0), 3, 1),
            ("Nightly with a build behind fails", "nightly", (0, 2, 0), 4, 1),
            ("Nightly behind its last version fails", "nightly", (0, 3, 0), 2, 1),
        ]
        # Tags name Stable releases. v0.1.0 goes on the first commit.
        tag_cases = [
            ("matching tag and shipped receipt pass", "stable", (0, 1, 0), 2, 0),
            ("tag and shipped receipt disagreement fails", "stable", (0, 1, 1), 2, 1),
            ("tags alone never prove complete history", "stable", None, 2, 1),
            ("Nightly ahead of the released version passes", "nightly", (0, 2, 0), 2, 0),
        ]
        # After v0.2.0 the version file is one release behind.
        late_cases = [
            ("Nightly that still names a released version fails", "nightly", (0, 2, 0), 2, 1),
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

        # A shortened history would give a build that is too low.
        shallow = Path(raw) / "shallow"
        subprocess.run(
            ["git", "clone", "-q", "--depth", "1", root.as_uri(), str(shallow)],
            check=True,
        )
        try:
            print(f"FAIL: a shallow clone is build {bundle_version(shallow)}",
                  file=sys.stderr)
            return 1
        except RuntimeError:
            pass
        output = io.StringIO()
        with contextlib.redirect_stdout(output), contextlib.redirect_stderr(output):
            actual = check(shallow, "nightly", (0, 2, 0), 0)
        if actual != 1 or "shallow" not in output.getvalue():
            print("FAIL: the gateway accepted a shallow clone", file=sys.stderr)
            return 1

    print(
        "OK: each commit raises the build by one, a shallow clone is refused; "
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
