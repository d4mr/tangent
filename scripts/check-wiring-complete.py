#!/usr/bin/env python3
"""Fail if the Chromium checkout carries edits that this repo cannot reproduce.

`/chromium/` is gitignored. Our own code lives at `chromium/src/tangent`, a
symlink to `tangent-chromium/`, and is therefore tracked normally. But surgical
edits to STOCK Chromium files are tracked only by being encoded as tuples in
`tangent-chromium/patches/apply-wiring.py` (including its chained removal
passes, or, for the two narrow upstream compatibility fixes,
`scripts/apply-chromium-compat.py`).

Without this check a stock file could be edited, built against and tested
against while the edit exists on one machine only. That build passes there, and
the tracked half does not compile anywhere else.

The check performs that reproduce-from-pristine proof non-destructively. It
materializes only the wiring scripts' stock paths from Chromium HEAD in a
temporary directory, runs both wiring gateways there, and byte-compares every
locally modified stock file with the replay. It also rejects untracked stock
files and a missing checkout. No build, network, or mutation of the real
checkout is involved.
"""

import re
import shutil
import subprocess
import sys
import tempfile
import os
from pathlib import Path


def repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


def checkout_stock_changes(chromium_src: Path) -> tuple[list[str], list[str]]:
    """Returns tracked and untracked changes outside tangent/.

    ``tangent/`` is the symlink to our tracked tree and is excluded. Gitignored
    build output is absent from porcelain status; every visible untracked stock
    source is divergence.
    """
    try:
        out = subprocess.run(
            ["git", "-C", str(chromium_src), "status", "--porcelain"],
            capture_output=True, text=True, check=True,
        ).stdout
    except (subprocess.CalledProcessError, FileNotFoundError) as error:
        sys.exit(f"ERROR: cannot read the Chromium checkout at {chromium_src}: {error}")

    modified = []
    untracked = []
    for line in out.splitlines():
        if not line:
            continue
        path = line[3:].strip()
        # Renames read "old -> new"; the new path is what matters.
        if " -> " in path:
            path = path.split(" -> ", 1)[1]
        if path == "tangent" or path.startswith("tangent/"):
            continue
        if line.startswith("??"):
            # `siso_result.json` is a documented root build receipt, never a
            # source input. Every other visible untracked stock file is
            # divergence regardless of suffix: includes, mojom/proto/grd,
            # manifests, and assets can all affect a build.
            if path != "siso_result.json":
                untracked.append(path)
        else:
            modified.append(path)
    return sorted(modified), sorted(untracked)


def wired_files(root: Path) -> set[str]:
    """Every stock path any wiring script names.

    Parsed by regex rather than by importing the scripts: importing would run
    module-level code, and this gate must be safe to run at any time.
    """
    wired: set[str] = set()
    sources = [
        root / "tangent-chromium" / "patches" / "apply-wiring.py",
        root / "scripts" / "apply-chromium-compat.py",
        # Chained from apply-wiring.py, so the replay already RUNS it -- but
        # the replay only materializes paths named in these sources, and a
        # target named nowhere else would be missing from the temp tree. Parse
        # it too, or a file this script alone edits reads as an uncaptured
        # local edit.
        root / "tangent-chromium" / "patches" /
        "remove-profile-signin-sync-surfaces.py",
        root / "tangent-chromium" / "patches" /
        "remove-bookmark-ntp-download-surfaces.py",
    ]
    # The suffix set must stay in step with checkout_stock_changes(), which
    # reports divergence regardless of suffix. A suffix listed there but not
    # here turns a correctly wired edit into a false "local edit" failure --
    # that is exactly what `.mojom` did the first time a wiring script needed
    # to edit an IPC definition.
    path_re = re.compile(
        r"[\"']((?:[\w.+-]+/)+[\w.+-]+\."
        r"(?:cc|mm|h|gn|gni|py|ts|js|css|html|grd|grdp|json|mojom|proto))[\"']"
    )
    for source in sources:
        if not source.is_file():
            continue
        for match in path_re.finditer(source.read_text()):
            candidate = match.group(1)
            # Skip our own tree and GN label targets (`//tangent/...`).
            if candidate.startswith(("tangent/", "//")):
                continue
            wired.add(candidate)
    return wired


def declared_links(root: Path) -> dict[str, str]:
    """Every `link_into <dest> <target>` pair link-tangent.sh declares.

    Both halves matter. Exempting a destination by NAME alone says "a path
    called `tangent` is fine here" -- which is an invitation to point that name
    somewhere else. See verify_links().
    """
    script = root / "scripts" / "link-tangent.sh"
    if not script.is_file():
        return {}
    pairs = re.findall(
        r'link_into\s+"([^"]+)"\s*(?:\\\s*)?\n?\s*"([^"]+)"',
        script.read_text(),
    )
    return {dest: target for dest, target in pairs}


def verify_links(chromium_src: Path, links: dict[str, str]) -> list[str]:
    """Confirm each declared path really is that symlink, pointing where stated.

    A name-only exemption is a supply-chain hole, not a convenience: replace
    `chromium/src/tangent` with a symlink to an uncommitted directory of
    modified C++ and every gate downstream stays green. The nested checkout
    reports it as untracked and the exemption discards it; the outer repository
    is clean because /chromium/ is gitignored; the release gateway then signs
    and ships code that its own receipt does not identify.

    So the exemption is conditional on the link being exactly what
    link-tangent.sh declares. Anything else -- a real directory, a dangling
    link, or a link retargeted at another tree -- is reported.
    """
    problems: list[str] = []
    for dest, target in sorted(links.items()):
        path = chromium_src / dest
        if not path.is_symlink():
            problems.append(
                f"{dest}: expected a symlink created by link-tangent.sh, "
                f"found {'a real path' if path.exists() else 'nothing'}")
            continue
        actual = os.readlink(path)
        if actual != target:
            problems.append(
                f"{dest}: symlink points at {actual!r}, but link-tangent.sh "
                f"declares {target!r}")
            continue
        if not path.resolve().is_dir():
            problems.append(f"{dest}: symlink resolves to nothing on disk")
    return problems


def linked_paths(root: Path) -> set[str]:
    """Paths link-tangent.sh materializes as symlinks into the checkout.

    Branding is wired by SYMLINK, not by editing a stock file: Chromium
    resolves branded assets through literal directories named `tangent` at
    four fixed locations, and owning them as links keeps one owner and avoids
    committing binaries into the Chromium checkout. link-tangent.sh is
    therefore a wiring script too, and its targets are reproducible on any
    machine that runs it -- so they must not be reported as local-only edits.
    Without this the branding links and this gate flatly contradict each other,
    and the contradiction only appears once both exist.
    """
    return set(declared_links(root))


def replay_wiring(root: Path,
                  chromium_src: Path,
                  wired: set[str]) -> Path:
    """Runs the real wiring gateways over pristine HEAD files in a temp tree."""
    replay = Path(tempfile.mkdtemp(prefix="tangent-wiring-replay-"))
    try:
        for path in sorted(wired):
            pristine = subprocess.run(
                ["git", "-C", str(chromium_src), "show", f"HEAD:{path}"],
                capture_output=True,
                check=False,
            )
            if pristine.returncode != 0:
                # A string literal in a wiring script can look path-like
                # without being one of its edit targets.
                continue
            target = replay / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(pristine.stdout)

        commands = [
            [
                sys.executable,
                str(root / "tangent-chromium" / "patches" /
                    "apply-wiring.py"),
                str(replay),
            ],
            [
                sys.executable,
                str(root / "scripts" / "apply-chromium-compat.py"),
                str(replay),
            ],
        ]
        for command in commands:
            result = subprocess.run(command, capture_output=True, text=True)
            if result.returncode != 0:
                raise RuntimeError(
                    f"wiring replay failed: {' '.join(command)}\n"
                    f"{result.stdout}{result.stderr}"
                )
        return replay
    except Exception:
        shutil.rmtree(replay, ignore_errors=True)
        raise


def normalized_contents(root: Path,
                        chromium_src: Path,
                        path: str,
                        contents: bytes) -> bytes:
    """Canonicalizes formatter-only drift before the exact semantic compare."""
    suffix = Path(path).suffix
    if suffix in {".cc", ".mm", ".h"}:
        clang_format = root / ".depot_tools" / "clang-format"
        if clang_format.is_file():
            environment = os.environ.copy()
            environment["CHROMIUM_BUILDTOOLS_PATH"] = str(
                chromium_src / "buildtools"
            )
            result = subprocess.run(
                [str(clang_format), f"--assume-filename={path}"],
                input=contents,
                capture_output=True,
                env=environment,
                cwd=chromium_src,
                check=True,
            )
            return result.stdout
    if suffix in {".gn", ".gni"}:
        gn = chromium_src / "buildtools" / "mac" / "gn"
        if gn.is_file():
            result = subprocess.run(
                [str(gn), "format", "--stdin"],
                input=contents,
                capture_output=True,
                check=True,
            )
            return result.stdout
    return contents


def main() -> int:
    root = repo_root()
    chromium_src = root / "chromium" / "src"
    if not chromium_src.is_dir():
        print(f"ERROR: no Chromium checkout at {chromium_src}",
              file=sys.stderr)
        return 1

    modified, untracked = checkout_stock_changes(chromium_src)
    wired = wired_files(root)
    links = declared_links(root)
    linked = set(links)

    # Run BEFORE the exemptions below are applied: those exemptions are only
    # sound if each link is what it claims to be.
    link_problems = verify_links(chromium_src, links)
    if link_problems:
        print(
            "ERROR: a Tangent source/branding link is not what "
            "link-tangent.sh declares.\n"
            "       These paths are exempt from the divergence check below, so "
            "a substituted\n"
            "       link would put unreviewed code into a signed release under "
            "a receipt that\n"
            "       does not identify it.\n",
            file=sys.stderr,
        )
        for problem in link_problems:
            print(f"  - {problem}", file=sys.stderr)
        print("\n       Fix: re-run ./scripts/link-tangent.sh.",
              file=sys.stderr)
        return 1
    uncaptured = [path for path in modified
                  if path not in wired and path not in linked]
    untracked = [path for path in untracked if path not in linked]

    if uncaptured or untracked:
        print(
            "ERROR: the Chromium checkout carries edits this repo cannot "
            "reproduce.\n"
            "       These files are modified but appear in no wiring script, so "
            "they exist\n"
            "       ONLY on this machine. A fresh checkout, CI, or another "
            "developer gets a\n"
            "       tree without them — and any tracked code depending on them "
            "will not build.\n",
            file=sys.stderr,
        )
        for path in uncaptured + untracked:
            print(f"  - {path}", file=sys.stderr)
        print(
            "\n       Fix: encode each edit in "
            "tangent-chromium/patches/apply-wiring.py,\n"
            "       or revert it. Then verify by reverting the file to pristine, "
            "re-running\n"
            "       the wiring, and confirming the diff comes back identical.",
            file=sys.stderr,
        )
        return 1

    replay = None
    try:
        replay = replay_wiring(root, chromium_src, wired)
        # Compare every path the replay materialized, not only paths currently
        # reported modified. A missing wiring application leaves the local file
        # pristine and therefore absent from git status — exactly the
        # false-green this proof exists to catch.
        replayed = sorted(path for path in wired if (replay / path).is_file())
        mismatched = [
            path
            for path in replayed
            if not (chromium_src / path).is_file()
            or normalized_contents(
                root, chromium_src, path, (chromium_src / path).read_bytes()
            )
            != normalized_contents(
                root, chromium_src, path, (replay / path).read_bytes()
            )
        ]
    except (OSError, RuntimeError, subprocess.SubprocessError) as error:
        print(f"ERROR: cannot prove Chromium wiring reproducibility: {error}",
              file=sys.stderr)
        return 1
    finally:
        if replay is not None:
            shutil.rmtree(replay, ignore_errors=True)

    if mismatched:
        print(
            "ERROR: stock Chromium files differ from a pristine wiring replay.",
            file=sys.stderr,
        )
        for path in mismatched:
            print(f"  - {path}", file=sys.stderr)
        print(
            "\n       Fix: encode every hunk in the wiring scripts or revert "
            "the local-only edits.",
            file=sys.stderr,
        )
        return 1

    print(f"OK: {len(replayed)} wired stock Chromium file(s) exactly match "
          f"a pristine replay; {len(modified)} are locally modified")
    return 0


if __name__ == "__main__":
    sys.exit(main())
