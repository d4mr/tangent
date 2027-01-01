#!/usr/bin/env python3
"""Copy-on-write snapshots of the shared tree's build output, for tests.

Every checkout builds in ONE Chromium tree (chromium_tree.py), one at a time,
under the machine's build lock. Running tests out of out/Tangent would have to
hold that lock too -- another checkout's build re-points the tree and rewrites
those binaries -- and the tests take longer than the builds. So a build ends by
cloning its output directory, and tests run from the clone outside the lock
while the next checkout builds.

A snapshot is
`<tree>/src/out/Tangent-snap-<checkout>-<sha>[-dirty]-<time>.noindex`. macOS
keeps a folder with that ending out of Spotlight, which would otherwise index
165k files while the tests run. It is:
- an APFS clone (clonefile(2), one syscall for the whole hierarchy: ~4 s and
  ~75 MB of metadata for 165k files) of the build directory. Its blocks are
  shared until the live tree rewrites them; only then do they cost disk.
- inside it, under the root of the clone, `tangent-snapshot/`: the manifest
  (which checkout built it, at which commit, which checkout the tree's
  `tangent` link served), and a clone of that checkout's Cargo dylib as it was
  when the build finished. Tests take the GPUI dylib from here, never from the
  checkout: cargo may rebuild the checkout's at any time, which SIGBUSes a
  process that has it mapped and pairs this C++ with another ABI.
- with the browser test program linked as one file (one_image.py).
It stays inside out/, because test binaries find src/ test data at ../../ from
their own directory. Nothing in it points back into the live out/Tangent.

The snapshot directory is the authority for its own contents and the manifest
inside it for whose it is. Snapshots are only ever created whole (cloned under
a temporary name, then renamed) and deleted whole (renamed to a trash name,
then removed by a detached process), so a half-made or half-deleted one is
never visible under a snapshot name.

Usage:
  build_snapshot.py create --checkout DIR [--build-dir out/Tangent] [TARGET...]
      Under the build lock, after a successful build. Prints the path.
  build_snapshot.py resolve --checkout DIR SNAPSHOT
      Prints SNAPSHOT's path if it belongs to DIR; refuses otherwise.
  build_snapshot.py field SNAPSHOT KEY      prints one manifest field
  build_snapshot.py list [--checkout DIR]
  build_snapshot.py gc [--max-age-hours N] [--keep K] [--min-free-gb G]
  build_snapshot.py guard [--min-free-gb G]   only the free-space rule; quiet
"""

from __future__ import annotations

import argparse
import ctypes
import datetime as dt
import errno
import fcntl
import json
import os
import shutil
import subprocess
import sys
import time
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
from chromium_tree import pointed_checkout, shared_chromium_dir  # noqa: E402
import one_image  # noqa: E402

PREFIX = "Tangent-snap-"
PARTIAL = ".Tangent-snap-partial-"
TRASH = ".Tangent-snap-trash-"
META = "tangent-snapshot"
MANIFEST = "manifest.json"
DYLIB = "libtangent_ui.dylib"
ONE_IMAGE = ("tangent_browser_tests",)
# Settings of a lab build that end up inside the binaries.
LAB = ("TANGENT_LOCAL_LAB", "TANGENT_SYNC_ORIGIN")
DEFAULT_MAX_AGE_HOURS = 12.0
DEFAULT_KEEP = 2
DEFAULT_MIN_FREE_GB = 15.0


class SnapshotError(RuntimeError):
    pass


def clonefile(source: Path, destination: Path) -> None:
    """clonefile(2): copy-on-write clone of a file or a whole directory tree."""
    libc = ctypes.CDLL(None, use_errno=True)
    libc.clonefile.argtypes = [ctypes.c_char_p, ctypes.c_char_p, ctypes.c_uint32]
    if libc.clonefile(os.fsencode(source), os.fsencode(destination), 0) != 0:
        code = ctypes.get_errno()
        raise SnapshotError(f"clonefile {source} -> {destination}: "
                            f"{os.strerror(code)}")


def require_build_lock() -> None:
    """Refuses unless some process holds the build lock (normally our parent).

    Cloning a directory that a build is writing would snapshot a mix of two
    builds, so creation happens only where the build itself ran: under the lock.
    """
    lock = os.environ.get("TANGENT_BUILD_LOCK", "/tmp/tangent-chromium-build.lock")
    try:
        fd = os.open(lock, os.O_RDONLY)
    except FileNotFoundError:
        fd = None
    if fd is not None:
        try:
            fcntl.flock(fd, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except OSError as error:
            if error.errno in (errno.EWOULDBLOCK, errno.EAGAIN):
                return
            raise
        finally:
            os.close(fd)
    raise SnapshotError(f"a snapshot is taken only under the build lock ({lock}); "
                        "use ./scripts/build-chromium.sh --snapshot")


def git(checkout: Path, *args: str) -> str:
    return subprocess.run(["git", "-C", str(checkout), *args], capture_output=True,
                          text=True, check=True).stdout.strip()


def out_dir(checkout: Path) -> Path:
    return shared_chromium_dir(checkout) / "src" / "out"


def free_gb(path: Path) -> float:
    stat = os.statvfs(path)
    return stat.f_bavail * stat.f_frsize / 1e9


def read_manifest(snapshot: Path) -> dict:
    try:
        return json.loads((snapshot / META / MANIFEST).read_text())
    except (OSError, ValueError) as error:
        raise SnapshotError(f"{snapshot} is not a build snapshot ({error})") from None


def snapshots(out: Path) -> list[tuple[Path, dict]]:
    """Every complete snapshot in OUT, oldest first."""
    found = []
    for path in out.glob(PREFIX + "*"):
        try:
            found.append((path, read_manifest(path)))
        except SnapshotError:
            continue  # not ours to judge, so never ours to delete
    return sorted(found, key=lambda item: item[1]["created"])


def in_use(snapshot: Path) -> bool:
    """Whether any process runs from, or names, the snapshot."""
    return subprocess.run(["pgrep", "-f", f"{snapshot}/"], capture_output=True
                          ).returncode == 0


def inputs(checkout: Path) -> dict:
    """What else than the checkout's revision ends up in the binaries."""
    secant = checkout.parent / "secant"
    version = shared_chromium_dir(checkout) / "src" / "chrome" / "VERSION"
    return {
        "secant": git(secant, "rev-parse", "HEAD") if (secant / ".git").exists() else None,
        "secant_dirty": (secant / ".git").exists()
        and bool(git(secant, "status", "--porcelain", "--untracked-files=no")),
        "chromium": ".".join(line.partition("=")[2] for line in version.read_text().split()),
        "xcode": os.environ.get("TANGENT_XCODE", ""),
        "lab": {name: os.environ[name] for name in LAB if os.environ.get(name)},
    }


def current(checkout: Path, targets: list[str]) -> Path | None:
    """The newest snapshot that holds what a build of TARGETS would give now.

    None if anything is uncommitted, because then a revision doesn't name it.
    """
    checkout = checkout.resolve()
    now = inputs(checkout)
    if now["secant_dirty"] or git(checkout, "status", "--porcelain", "--untracked-files=no"):
        return None
    head = git(checkout, "rev-parse", "HEAD")
    for path, manifest in reversed(snapshots(out_dir(checkout))):
        if (Path(manifest["checkout"]) == checkout and manifest["head"] == head
                and not manifest["dirty"] and manifest.get("inputs") == now
                and set(targets) <= set(manifest["targets"])):
            return path
    return None


def create(checkout: Path, build_dir: str, targets: list[str]) -> Path:
    require_build_lock()
    checkout = checkout.resolve()
    src = shared_chromium_dir(checkout) / "src"
    served = pointed_checkout(src)
    if served != checkout:
        raise SnapshotError(f"the shared tree serves {served}, not {checkout}; "
                            "snapshot right after building from this checkout")
    build = src / build_dir
    if not (build / "build.ninja").is_file():
        raise SnapshotError(f"{build} is not a build directory")
    head = git(checkout, "rev-parse", "HEAD")
    dirty = bool(git(checkout, "status", "--porcelain", "--untracked-files=no"))
    created = dt.datetime.now().astimezone()
    name = (f"{PREFIX}{checkout.name}-{head[:9]}{'-dirty' if dirty else ''}-"
            f"{created:%Y%m%d-%H%M%S}.noindex")
    partial = src / "out" / f"{PARTIAL}{name}"
    final = src / "out" / name
    if final.exists():
        raise SnapshotError(f"{final} already exists")
    started = time.monotonic()
    clonefile(build, partial)
    try:
        meta = partial / META
        meta.mkdir()
        dylib = checkout / "tangent-ui" / "target" / "release" / DYLIB
        if dylib.is_file():
            clonefile(dylib, meta / DYLIB)
        cloned = time.monotonic()
        for program in ONE_IMAGE:
            if program in targets:
                try:
                    one_image.link(partial, program)
                except one_image.LinkError as error:
                    raise SnapshotError(str(error)) from None
        manifest = {
            "checkout": str(checkout),
            "head": head,
            "dirty": dirty,
            "served_link": os.readlink(src / "tangent"),
            "tangent_chromium": str(checkout / "tangent-chromium"),
            "build_dir": build_dir,
            "targets": targets,
            "inputs": inputs(checkout),
            "dylib": str(meta / DYLIB) if dylib.is_file() else None,
            "created": created.isoformat(timespec="seconds"),
            "clone_seconds": round(cloned - started, 2),
            "link_seconds": round(time.monotonic() - cloned, 2),
        }
        (meta / MANIFEST).write_text(json.dumps(manifest, indent=2) + "\n")
        partial.rename(final)
    except BaseException:
        discard(partial)
        raise
    # The manifest names the final path; the dylib field is rewritten to match.
    manifest["dylib"] = str(final / META / DYLIB) if manifest["dylib"] else None
    (final / META / MANIFEST).write_text(json.dumps(manifest, indent=2) + "\n")
    return final


def resolve(checkout: Path, snapshot: str) -> Path:
    """SNAPSHOT (a path or a bare name) if it is a snapshot of CHECKOUT."""
    checkout = checkout.resolve()
    out = out_dir(checkout)
    path = Path(snapshot) if "/" in snapshot else out / snapshot
    path = path.resolve()
    if path.parent != out.resolve() or not path.name.startswith(PREFIX):
        raise SnapshotError(f"{snapshot} is not a snapshot in {out}")
    manifest = read_manifest(path)
    if Path(manifest["checkout"]) != checkout:
        raise SnapshotError(
            f"{path.name} was built from {manifest['checkout']}, not {checkout}.\n"
            "       Its code is another checkout's; test your own: "
            "./scripts/build-chromium.sh --snapshot <targets>")
    return path


def discard(path: Path) -> None:
    """Make PATH invisible under its name now; remove its files in the background.

    The removal process is detached and inherits no descriptors (Popen closes
    them), so it can never keep the build lock held after our caller exits.
    """
    if not path.exists():
        return
    trash = path.with_name(f"{TRASH}{path.name.removeprefix(PARTIAL)}-{os.getpid()}")
    path.rename(trash)
    subprocess.Popen(["/bin/rm", "-rf", str(trash)], stdin=subprocess.DEVNULL,
                     stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL,
                     start_new_session=True)


def collect(out: Path, max_age_hours: float | None, keep: int | None,
            min_free_gb: float | None, protect: frozenset[Path] = frozenset(),
            now: dt.datetime | None = None,
            owner: Path | None = None) -> list[tuple[Path, str]]:
    """Discard expired snapshots, then the oldest while disk is short.

    Returns (snapshot, reason) for each one discarded. A snapshot in PROTECT,
    or one some process is running from, is never discarded. With OWNER, only
    age ends another checkout's: it may be about to test a fresh one.
    """
    now = now or dt.datetime.now().astimezone()
    present = snapshots(out)
    ours = [(path, manifest) for path, manifest in present
            if owner is None or Path(manifest["checkout"]) == owner]
    doomed: dict[Path, str] = {}
    if max_age_hours is not None:
        for path, manifest in present:
            age = now - dt.datetime.fromisoformat(manifest["created"])
            if age > dt.timedelta(hours=max_age_hours):
                doomed[path] = f"older than {max_age_hours:g} h"
    if keep is not None:
        by_checkout: dict[str, list[Path]] = {}
        for path, manifest in ours:
            by_checkout.setdefault(manifest["checkout"], []).append(path)
        for paths in by_checkout.values():
            for path in paths[:-keep] if keep else paths:
                doomed.setdefault(path, f"beyond the newest {keep} of its checkout")
    discarded = []
    for path, _ in present:
        if path in doomed and path not in protect and not in_use(path):
            discard(path)
            discarded.append((path, doomed[path]))
    if min_free_gb is not None:
        # A discarded snapshot's blocks come back only as the background rm
        # proceeds, and only the ones the live tree no longer shares, so free
        # space cannot tell us how many to drop. Drop the oldest unused one per
        # call; the guard hook runs often and continues while still short.
        if free_gb(out) < min_free_gb:
            for path, _ in ours:
                if path.exists() and path not in protect and not in_use(path):
                    discard(path)
                    discarded.append((path, f"free space below {min_free_gb:g} GB"))
                    break
    return discarded


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    sub = parser.add_subparsers(dest="command", required=True)
    p = sub.add_parser("create")
    p.add_argument("--checkout", type=Path, required=True)
    p.add_argument("--build-dir", default="out/Tangent")
    p.add_argument("targets", nargs="*")
    p = sub.add_parser("resolve")
    p.add_argument("--checkout", type=Path, required=True)
    p.add_argument("snapshot")
    p = sub.add_parser("current")
    p.add_argument("--checkout", type=Path, required=True)
    p.add_argument("targets", nargs="*")
    p = sub.add_parser("field")
    p.add_argument("snapshot", type=Path)
    p.add_argument("key")
    p = sub.add_parser("list")
    p.add_argument("--checkout", type=Path, default=Path.cwd())
    p.add_argument("--mine", action="store_true")
    for name in ("gc", "guard"):
        p = sub.add_parser(name)
        p.add_argument("--checkout", type=Path, default=Path.cwd())
        p.add_argument("--min-free-gb", type=float, default=DEFAULT_MIN_FREE_GB)
        p.add_argument("--protect", type=Path, action="append", default=[])
        if name == "gc":
            p.add_argument("--max-age-hours", type=float, default=DEFAULT_MAX_AGE_HOURS)
            p.add_argument("--keep", type=int, default=DEFAULT_KEEP)
    args = parser.parse_args()
    try:
        if args.command == "create":
            print(create(args.checkout, args.build_dir, args.targets))
        elif args.command == "resolve":
            print(resolve(args.checkout, args.snapshot))
        elif args.command == "current":
            print(current(args.checkout, args.targets) or "")
        elif args.command == "field":
            value = read_manifest(args.snapshot)[args.key]
            print("" if value is None else value)
        elif args.command == "list":
            checkout = args.checkout.resolve()
            for path, manifest in snapshots(out_dir(checkout)):
                if args.mine and Path(manifest["checkout"]) != checkout:
                    continue
                print(f"{manifest['created']}  {path}")
        else:
            # The guard runs before every agent Bash call: answer the common
            # case (disk not short) from one statvfs, before asking git where
            # the tree is. The tree and checkouts share a volume.
            if (args.command == "guard" and args.checkout.is_dir()
                    and free_gb(args.checkout) >= args.min_free_gb):
                return 0
            out = out_dir(args.checkout.resolve())
            if not out.is_dir():
                return 0
            protect = frozenset(path.resolve() for path in args.protect)
            # An upgrade needs both builds, including the inactive one.
            # The baseline must also survive the candidate build's own GC.
            for key in ("TANGENT_UPGRADE_FROM", "TANGENT_UPGRADE_TO"):
                if os.environ.get(key):
                    protect |= {resolve(args.checkout, os.environ[key])}
            if args.command == "gc":
                gone = collect(out, args.max_age_hours, args.keep,
                               args.min_free_gb, protect,
                               owner=args.checkout.resolve())
            else:
                gone = collect(out, None, None, args.min_free_gb, protect)
            for path, reason in gone:
                print(f"discarded {path.name} ({reason})", file=sys.stderr)
    except SnapshotError as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
