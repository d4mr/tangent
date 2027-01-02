#!/usr/bin/env python3
"""Point the one shared Chromium tree at a Tangent checkout.

Every checkout -- the main one and every git worktree -- builds in ONE
Chromium tree that never moves (scripts/lib/chromium_tree.py says where and
why). Building from a checkout first points the tree at it, while holding the
machine's build lock (scripts/build-chromium.sh). Tangent enters the tree
three ways, and this program is the only writer of all three:

1. TREE_LINKS: absolute symlinks from the tree into the checkout. The
   `tangent` link is the record of which checkout the tree serves; nothing
   else stores that, so nothing can disagree with it. The Rust dylib needs no
   link of its own: GN reads it through the tracked relative symlink
   tangent-chromium/packaging/libtangent_ui.dylib, which follows `tangent` to
   the checkout's tangent-ui/target/release.

2. Stock-file wiring. The checkout's own patch series is replayed over pristine
   HEAD copies, exactly as scripts/check-wiring-complete.py does, and only
   files whose content changes are written. Stock files the previous
   checkout (or any earlier switch) wired and this one does not are restored
   to pristine. A wired file holding content no wiring produces is saved to
   chromium/stock-edit-backups/ before it is overwritten. Stock files no
   wiring names are never touched; scripts/check-wiring-complete.py reports
   them.

3. Input mtimes. Siso (v1.6.3) decides staleness by mtime alone:
   re-pointing a symlink at a copy with identical bytes
   and a newer mtime rebuilds; at a copy with DIFFERENT bytes and an older
   mtime, it silently does not. Re-pointing a link swaps every file behind it
   for another checkout's copy, whose mtime says nothing about the last
   build. So every file this program presents to the tree gets a chosen
   mtime:

   a. If the same bytes have been presented at that path, with some mtime,
      since the last Siso run began (the presented record, below): the
      oldest such mtime. Every state the tree presents gets a correct
      verdict from Siso (the invariant this program keeps); with no Siso run
      since, the outputs have not moved, so that state's verdict still holds.
      A served file found in a state the record does not hold was edited
      outside this program, perhaps mid-build, and voids its path's pairs.
   b. Otherwise: now, which is newer than every output, so everything that
      reads the file rebuilds.

   Rule (b) alone would be correct, but it would turn a round trip that
   never built (main -> worktree -> main) into a rebuild of every differing
   file, and a switch to identical content into a rebuild of everything.

The presented record (chromium/tangent-presented-inputs.json) holds those
(content hash -> mtime) pairs per path. build-chromium.sh resets it to what
the tree presents immediately before each real Siso run (`--record`); each
switch adds the states it replaces and the states it presents. It is
disposable: without it a switch is merely less precise. It is only sound
while every Siso run in the tree goes through build-chromium.sh, which the
build-dir guard hook already enforces.

Usage:
  point-chromium-tree.py [--checkout DIR]   point the tree (default: this checkout)
  point-chromium-tree.py --record           write the presented record (build-chromium.sh)
  point-chromium-tree.py --status           print which checkout the tree serves
"""

import argparse
import datetime
import errno
import fcntl
import hashlib
import importlib.util
import json
import os
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

SCRIPTS = Path(__file__).resolve().parent
sys.path.insert(0, str(SCRIPTS / "lib"))
from chromium_tree import pointed_checkout, shared_chromium_dir  # noqa: E402

# Tree path -> checkout-relative source. scripts/check-wiring-complete.py reads
# this assignment as a literal (it never imports this file) and exempts
# exactly these paths, provided each is the symlink declared here.
TREE_LINKS = {
    # Tangent's C++, GN files and patch scripts: //tangent.
    "tangent": "tangent-chromium",
    # Branding. Chromium resolves every branded asset through
    # `branding_path_component`: literal directories named `tangent` for a
    # release (and Nightly, whose icon is swapped at packaging) and
    # `tangent-dev` for a dev build, which is how the dev app gets its own
    # macOS icon. Links rather than overwriting chrome/app/theme/chromium/,
    # because binary assets committed into the Chromium checkout fight every
    # rebase, and because branding then keeps one owner. See
    # tangent-chromium/branding/README.md.
    "chrome/app/theme/tangent":
        "tangent-chromium/branding/theme/tangent",
    "chrome/app/theme/default_100_percent/tangent":
        "tangent-chromium/branding/theme/default_100_percent/tangent",
    "chrome/app/theme/default_200_percent/tangent":
        "tangent-chromium/branding/theme/default_200_percent/tangent",
    "chrome/app/theme/tangent-dev":
        "tangent-chromium/branding/theme/tangent-dev",
    "chrome/app/theme/default_100_percent/tangent-dev":
        "tangent-chromium/branding/theme/default_100_percent/tangent-dev",
    "chrome/app/theme/default_200_percent/tangent-dev":
        "tangent-chromium/branding/theme/default_200_percent/tangent-dev",
    "components/vector_icons/tangent":
        "tangent-chromium/branding/vector_icons/tangent",
    "components/vector_icons/tangent-dev":
        "tangent-chromium/branding/vector_icons/tangent-dev",
}

# A dangling branding link fails deep inside grit with an unhelpful message,
# so surface it here instead.
BRANDING_PROBES = (
    "chrome/app/theme/tangent/BRANDING",
    "chrome/app/theme/tangent-dev/mac/app.icns",
    "chrome/app/theme/default_100_percent/tangent/product_logo_32.png",
    "chrome/app/theme/default_200_percent/tangent/product_logo_32.png",
    "chrome/app/theme/default_100_percent/tangent-dev/product_logo_32.png",
    "chrome/app/theme/default_200_percent/tangent-dev/product_logo_32.png",
    "components/vector_icons/tangent/product.icon",
    "components/vector_icons/tangent-dev/product.icon",
)

# Every link source lives under this directory, so walking it once covers
# everything the links present.
LINKED_ROOT = "tangent-chromium"
PRESENTED_RECORD = "tangent-presented-inputs.json"
BACKUP_DIR = "stock-edit-backups"


class SwitchError(Exception):
    pass


def load_checker(scripts=SCRIPTS):
    spec = importlib.util.spec_from_file_location(
        "check_wiring_complete", scripts / "check-wiring-complete.py")
    checker = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(checker)
    return checker


def checker_for(checkout: Path):
    # A legacy checkout describes its own edits. Never infer its stock paths
    # from another revision's manifest or mix the two replay formats.
    if (checkout / "tangent-chromium/patches/manifest.json").exists():
        return load_checker()
    scripts = checkout / "scripts"
    if not (scripts / "check-wiring-complete.py").is_file():
        raise SwitchError(f"missing Chromium patch manifest in {checkout}")
    return load_checker(scripts)


def require_build_lock() -> None:
    """Refuses unless some process holds the build lock (normally our parent).

    The lock is advisory, so this probes it: if WE can take it, nobody holds
    it, and a switch now could land under another checkout's build.
    """
    lock = os.environ.get("TANGENT_BUILD_LOCK",
                          "/tmp/tangent-chromium-build.lock")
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
    raise SwitchError(
        f"the shared Chromium tree changes only under the build lock ({lock}).\n"
        "       Use ./scripts/link-tangent.sh or ./scripts/build-chromium.sh, "
        "which take it.")


def digest(path: Path) -> str:
    sha = hashlib.sha256()
    with path.open("rb") as handle:
        for block in iter(lambda: handle.read(1 << 20), b""):
            sha.update(block)
    return sha.hexdigest()


def linked_files(checkout: Path) -> dict[str, Path]:
    """Every regular file the links present, keyed by its path under LINKED_ROOT.

    File symlinks are followed (that is how the dylib is presented); a
    dangling one, such as the dylib before the first Cargo build, is absent.
    """
    root = checkout / LINKED_ROOT
    files: dict[str, Path] = {}
    for directory, dirnames, filenames in os.walk(root):
        dirnames[:] = [name for name in dirnames if name != "__pycache__"]
        for name in filenames:
            path = Path(directory) / name
            if path.is_file():
                files[path.relative_to(root).as_posix()] = path
    return files


def stock_diff(checker, chromium_src: Path, paths: list[str]) -> bytes:
    """`git diff HEAD` of `paths`, each against its own repository, with
    paths relative to chromium/src so the patch applies from there."""
    by_repo: dict[str, list[str]] = {}
    for path in sorted(paths):
        repo, inner = checker.owning_repo(chromium_src, path)
        by_repo.setdefault(repo, []).append(inner)
    return b"".join(
        subprocess.run(
            ["git", "-C", str(chromium_src / repo), "diff", "--binary", "--no-ext-diff", "HEAD",
             *([f"--src-prefix=a/{repo}/", f"--dst-prefix=b/{repo}/"] if repo else []),
             "--", *inner],
            capture_output=True, check=True).stdout
        for repo, inner in by_repo.items())


def modified_stock_files(checker, chromium_src: Path,
                         candidates: set[str]) -> set[str]:
    """Which `candidates` differ from their own repository's HEAD
    (checker.owning_repo: chromium/src, or a nested one).

    Scoped by pathspec: an unscoped diff lstat()s all ~400k files of the tree
    (12 s per build).
    """
    by_repo: dict[str, list[str]] = {}
    for path in sorted(candidates):
        repo, inner = checker.owning_repo(chromium_src, path)
        by_repo.setdefault(repo, []).append(inner)
    modified = set()
    for repo, inner in by_repo.items():
        out = subprocess.run(
            ["git", "-C", str(chromium_src / repo), "diff", "--binary", "--no-ext-diff", "HEAD",
             "--name-only", "-z", "--", *inner],
            capture_output=True, check=True).stdout.decode()
        prefix = f"{repo}/" if repo else ""
        modified |= {prefix + path for path in out.split("\0") if path}
    return modified


Record = dict[str, dict[str, int]]   # key -> {sha256: mtime_ns}


def load_record(chromium_dir: Path) -> Record:
    try:
        files = json.loads((chromium_dir / PRESENTED_RECORD).read_text())["files"]
        return {key: {sha: int(mtime) for sha, mtime in pairs.items()}
                for key, pairs in files.items()}
    except (OSError, ValueError, KeyError, TypeError, AttributeError):
        return {}


def last_build(chromium_dir: Path) -> dict:
    """{"recorded": when, "checkout": from where} of the last real Siso run."""
    try:
        header = json.loads((chromium_dir / PRESENTED_RECORD).read_text())
        return {"recorded": str(header["recorded"]),
                "checkout": str(header["checkout"])}
    except (OSError, ValueError, KeyError, TypeError):
        return {"recorded": None, "checkout": None}


def save_record(chromium_dir: Path, record: Record, build: dict) -> None:
    target = chromium_dir / PRESENTED_RECORD
    temporary = target.with_name(f".{target.name}.tmp")
    temporary.write_text(json.dumps({**build, "files": record},
                                    indent=0, sort_keys=True))
    os.replace(temporary, target)


def presented(record: Record, key: str, sha: str, mtime_ns: int) -> None:
    """Notes that the tree presents (sha, mtime) at `key` (rule a's source)."""
    pairs = record.setdefault(key, {})
    pairs[sha] = min(mtime_ns, pairs.get(sha, mtime_ns))


def snapshot(checker, checkout: Path, chromium_src: Path) -> Record:
    """The pairs the tree presents while it serves `checkout`."""
    record: Record = {}
    for rel, path in linked_files(checkout).items():
        presented(record, f"tangent/{rel}", digest(path), path.stat().st_mtime_ns)
    for path in sorted(checker.wired_files(checkout)):
        live = chromium_src / path
        if live.is_file():
            presented(record, f"stock/{path}", digest(live),
                      live.stat().st_mtime_ns)
    return record


def set_mtime(path: Path, sha: str, mtime_ns: int | None) -> bool:
    """Gives `path` the chosen mtime; True when it changed.

    Re-reads afterwards: an edit landing between the hash and the utime
    would otherwise keep a borrowed (older) mtime for new content.
    """
    now = time.time_ns()
    target = now if mtime_ns is None else mtime_ns
    if path.stat().st_mtime_ns == target:
        return False
    os.utime(path, ns=(now, target))
    if mtime_ns is not None and digest(path) != sha:
        os.utime(path, ns=(now, time.time_ns()))
    return True


def write_atomically(path: Path, contents: bytes, mtime_ns: int | None) -> None:
    mode = path.stat().st_mode & 0o7777 if path.exists() else 0o644
    fd, temporary = tempfile.mkstemp(dir=path.parent, prefix=f".{path.name}.")
    try:
        with os.fdopen(fd, "wb") as handle:
            handle.write(contents)
        os.chmod(temporary, mode)
        if mtime_ns is not None:
            os.utime(temporary, ns=(time.time_ns(), mtime_ns))
        os.replace(temporary, path)
    except BaseException:
        Path(temporary).unlink(missing_ok=True)
        raise


def stock_targets(checker, checkout: Path, chromium_src: Path,
                  wired: set[str]) -> dict[str, bytes]:
    """What `checkout`'s wiring makes of each stock file it names."""
    replay = checker.replay_wiring(checkout, chromium_src, wired)
    try:
        return {path: (replay / path).read_bytes()
                for path in wired if (replay / path).is_file()}
    finally:
        shutil.rmtree(replay, ignore_errors=True)


def describe(checkout: Path) -> str:
    def git(*args: str) -> str:
        result = subprocess.run(["git", "-C", str(checkout), *args],
                                capture_output=True, text=True, check=False)
        return result.stdout.strip() or "?"
    branch = git("rev-parse", "--abbrev-ref", "HEAD")
    head = git("rev-parse", "--short", "HEAD")
    dirty = " +uncommitted" if git("status", "--porcelain",
                                   "--untracked-files=no") not in ("", "?") else ""
    return f"{checkout} ({branch} @ {head}{dirty})"


def point(checkout: Path, chromium_src: Path) -> None:
    require_build_lock()
    checker = checker_for(checkout)
    chromium_dir = chromium_src.parent
    old = pointed_checkout(chromium_src)
    if old is not None and not old.is_dir():
        old = None

    # ---- Validate everything before changing anything. ------------------
    for dest in TREE_LINKS:
        path = chromium_src / dest
        if path.exists() and not path.is_symlink():
            raise SwitchError(f"refusing to replace non-symlink path: {path}")
    for source in TREE_LINKS.values():
        if not (checkout / source).is_dir():
            raise SwitchError(f"{checkout} has no {source}/; not a Tangent checkout")

    previous = checker_for(old) if old and old != checkout else checker
    record = load_record(chromium_dir)
    build = last_build(chromium_dir)
    if not record and old is not None:
        # No record: the first switch, or it was deleted. The tree as it
        # stands is the baseline -- the assumption Siso itself makes about
        # whatever it finds. Without this, every file would be "changed".
        record = snapshot(previous, old, chromium_src)

    wired_new = checker.wired_files(checkout)
    wired_old = previous.wired_files(old) if old is not None else set()
    # Every stock file any switch may have written: both checkouts' wiring,
    # and whatever earlier switches recorded (a patch removed since).
    written_before = {key.removeprefix("stock/") for key in record
                      if key.startswith("stock/")}
    modified = modified_stock_files(
        checker, chromium_src, wired_new | wired_old | written_before)

    targets = stock_targets(checker, checkout, chromium_src, wired_new)
    restore = modified - set(targets)
    originals = checker.pristine_files(chromium_src, restore)
    for path in sorted(restore):
        if path not in originals:
            raise SwitchError(f"{path} is modified but absent from HEAD")
        targets[path] = originals[path]
    known_old = (stock_targets(previous, old, chromium_src, wired_old)
                 if old is not None and old != checkout else {})

    # A served file whose live state is none of its recorded pairs changed
    # outside this program -- an edit, possibly one landing mid-build while
    # Siso compiled either version. No recorded state of that path is known
    # to hold a correct verdict any more, so none may be borrowed.
    if old is not None:
        for rel, path in linked_files(old).items():
            pairs = record.get(f"tangent/{rel}")
            if (pairs is not None
                    and pairs.get(digest(path)) != path.stat().st_mtime_ns):
                del record[f"tangent/{rel}"]

    # ---- 1. Mtimes of everything the links will present. ----------------
    carried = touched = 0
    for rel, path in sorted(linked_files(checkout).items()):
        # The live files of the checkout being replaced are NOT added as
        # presented states: an edit that kept an old mtime (cp -p, rsync -t)
        # never got a correct verdict, and vouching for it would carry the
        # staleness into this checkout. Only snapshots and states this
        # program chose are trusted.
        key = f"tangent/{rel}"
        sha = digest(path)
        mtime = record.get(key, {}).get(sha)
        if mtime is None and old == checkout:
            # Nothing is re-pointed here: leave the file exactly as Siso
            # already sees it (an edit since the record is newer than its
            # outputs by itself). Sessions edit the served checkout; phantom
            # mtime changes make their editors report modified files.
            mtime = path.stat().st_mtime_ns
        if set_mtime(path, sha, mtime):
            if mtime is None:
                touched += 1
            else:
                carried += 1
        presented(record, key, digest(path), path.stat().st_mtime_ns)

    # ---- 2. Links. ------------------------------------------------------
    for dest, source in TREE_LINKS.items():
        path = chromium_src / dest
        target = str(checkout / source)
        if path.is_symlink() and os.readlink(path) == target:
            continue
        path.parent.mkdir(parents=True, exist_ok=True)
        temporary = path.with_name(f".{path.name}.tangent-link")
        temporary.unlink(missing_ok=True)
        temporary.symlink_to(target)
        os.replace(temporary, path)
    for probe in BRANDING_PROBES:
        if not (chromium_src / probe).exists():
            raise SwitchError(
                f"branding link resolves to nothing: {probe}\n"
                "       Run ./scripts/make-icons.py --verify to see what is missing.")

    # ---- 3. Stock files. ------------------------------------------------
    rewrites: dict[str, bytes] = {}
    for path, contents in sorted(targets.items()):
        live_path = chromium_src / path
        live = live_path.read_bytes() if live_path.is_file() else None
        if live == contents:
            continue
        rewrites[path] = contents
    unknown = [path for path in rewrites
               if (chromium_src / path).is_file()
               and (chromium_src / path).read_bytes() != known_old.get(path)
               and path in modified]
    backup = None
    if unknown:
        # Wired, but neither pristine nor any checkout's wiring: a hand edit
        # or a wiring change since the last switch. Kept, never lost.
        (chromium_dir / BACKUP_DIR).mkdir(exist_ok=True)
        stamp = datetime.datetime.now().strftime("%Y%m%d-%H%M%S")
        backup = chromium_dir / BACKUP_DIR / f"{stamp}.diff"
        backup.write_bytes(stock_diff(checker, chromium_src, unknown))
    for path, contents in rewrites.items():
        key = f"stock/{path}"
        live = chromium_src / path
        if live.is_file():
            # Unlike a checkout's files, a stock file changes only through
            # switches (under the lock, never mid-build) or from pristine, so
            # the state being replaced is one Siso judged correctly.
            presented(record, key, digest(live), live.stat().st_mtime_ns)
        sha = hashlib.sha256(contents).hexdigest()
        write_atomically(live, contents, record.get(key, {}).get(sha))
        presented(record, key, sha, live.stat().st_mtime_ns)
    save_record(chromium_dir, record, build)

    # ---- Report. --------------------------------------------------------
    if old != checkout:
        was = describe(old) if old is not None else "nothing"
        print(f"Pointed the Chromium tree at this checkout (was {was}).")
    print(f"  inputs: {carried} mtime(s) restored to a state Siso has seen, "
          f"{touched} touched as changed")
    print(f"  stock files: {len(rewrites)} rewritten to this checkout's wiring"
          + (f"; previous contents of {len(unknown)} saved to {backup}"
             if backup else ""))
    for path in sorted(rewrites):
        print(f"    {path}")


def prepare_repin(chromium_src: Path, version: str) -> None:
    """Back up all owned stock changes before restoring any repository."""
    require_build_lock()
    checkout = pointed_checkout(chromium_src) or SCRIPTS.parent
    checker = load_checker()
    wired = checker_for(checkout).wired_files(checkout)
    nested = {checker.owning_repo(chromium_src, p)[0] for p in wired} - {""}
    modified, untracked = checker.checkout_stock_changes(chromium_src, nested)
    unknown = (set(untracked) - TREE_LINKS.keys()) | (set(modified) - wired)
    if unknown:
        raise SwitchError(f"unowned stock changes before repin: {sorted(unknown)}")
    for repo in sorted(nested | {""}):
        if subprocess.run(["git", "diff", "--cached", "--quiet"],
                          cwd=chromium_src / repo).returncode:
            raise SwitchError(f"cannot repin with staged changes in {chromium_src / repo}")
    if not modified:
        return
    diff = stock_diff(checker, chromium_src, modified)
    if not diff:
        raise SwitchError("cannot back up changed stock files")
    with tempfile.NamedTemporaryFile(dir=chromium_src.parent, prefix=f"prepin-{version}-",
                                     suffix=".diff", delete=False) as backup:
        backup.write(diff)
        backup.flush()
        os.fsync(backup.fileno())
    print(f"Saved stock edits to {backup.name}", flush=True)
    by_repo: dict[str, list[str]] = {}
    for path in modified:
        repo, inner = checker.owning_repo(chromium_src, path)
        by_repo.setdefault(repo, []).append(inner)
    for repo, paths in by_repo.items():
        subprocess.run(["git", "restore", "--worktree", "--", *paths],
                       cwd=chromium_src / repo, check=True)


def record_presented(chromium_src: Path) -> None:
    """Resets the record to what the Siso run about to start will see."""
    require_build_lock()
    checkout = pointed_checkout(chromium_src)
    if checkout is None:
        raise SwitchError("the tree's `tangent` link resolves to no checkout")
    record = snapshot(checker_for(checkout), checkout, chromium_src)
    save_record(chromium_src.parent, record, {
        "recorded": datetime.datetime.now().isoformat(timespec="seconds"),
        "checkout": str(checkout),
    })


def status(chromium_src: Path) -> None:
    checkout = pointed_checkout(chromium_src)
    build = last_build(chromium_src.parent)
    print(f"Chromium tree: {chromium_src}")
    print(f"  serves: {describe(checkout) if checkout else 'no checkout'}")
    if build["recorded"]:
        print(f"  last build started: {build['recorded']} from {build['checkout']}")
    else:
        print("  last build started: unknown (no presented record)")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    group = parser.add_mutually_exclusive_group()
    group.add_argument("--checkout", type=Path, default=SCRIPTS.parent)
    group.add_argument("--record", action="store_true")
    group.add_argument("--status", action="store_true")
    group.add_argument("--prepare-repin", metavar="OLD_VERSION")
    args = parser.parse_args()

    checkout = args.checkout.resolve()
    chromium_src = shared_chromium_dir(SCRIPTS.parent) / "src"
    if not chromium_src.is_dir():
        print(f"ERROR: no Chromium tree at {chromium_src}. "
              "Run ./scripts/fetch-chromium.sh first.", file=sys.stderr)
        return 1
    try:
        if args.status:
            status(chromium_src)
        elif args.prepare_repin:
            prepare_repin(chromium_src, args.prepare_repin)
        elif args.record:
            record_presented(chromium_src)
        else:
            point(checkout, chromium_src)
    except (SwitchError, RuntimeError, subprocess.CalledProcessError) as error:
        print(f"ERROR: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
