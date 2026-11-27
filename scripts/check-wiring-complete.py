#!/usr/bin/env python3
"""Fail if the Chromium checkout carries edits that this repo cannot reproduce.

`/chromium/` is gitignored. Our own code lives at `chromium/src/tangent`, a
symlink to `tangent-chromium/`, and is therefore tracked normally. But surgical
edits to STOCK Chromium files are tracked only by being encoded as tuples in
`tangent-chromium/patches/apply-wiring.py` (including its chained removal
passes, or, for narrow upstream compatibility backports,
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

Some wired files live in nested repositories: Chromium carries DEPS such as
third_party/devtools-frontend/src as gitlinks, and chromium/src's git neither
holds their files at HEAD nor reports edits inside them (the tree sets
diff.ignoreSubmodules=dirty). Every path is therefore read from, and checked
against, the repository that owns it (owning_repo): pristine copies come from
that repository's own HEAD, and each nested repository that owns a wired
file is scanned for edits like chromium/src itself.
"""

import ast
import re
import shutil
import subprocess
import sys
import tempfile
import os
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
from chromium_tree import shared_chromium_dir  # noqa: E402


def repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


def owning_repo(chromium_src: Path, path: str) -> tuple[str, str]:
    """The repository that tracks `path`: its directory under chromium/src
    ("" for chromium/src itself) and `path` inside it.

    A nested repository is the deepest ancestor directory with its own
    `.git`: a stat per ancestor, never a git process.
    """
    parts = Path(path).parts
    for depth in range(len(parts) - 1, 0, -1):
        prefix = Path(*parts[:depth])
        if (chromium_src / prefix / ".git").exists():
            return prefix.as_posix(), Path(*parts[depth:]).as_posix()
    return "", path


def checkout_stock_changes(chromium_src: Path,
                           nested: set[str]) -> tuple[list[str], list[str]]:
    """Returns tracked and untracked changes outside tangent/, in
    chromium/src and in each `nested` repository (paths under chromium/src).

    ``tangent/`` is the symlink to our tracked tree and is excluded. Gitignored
    build output is absent from porcelain status; every visible untracked stock
    source is divergence.
    """
    lines = []
    for repo in ["", *sorted(nested)]:
        try:
            out = subprocess.run(
                ["git", "-C", str(chromium_src / repo), "status", "--porcelain"],
                capture_output=True, text=True, check=True,
            ).stdout
        except (subprocess.CalledProcessError, FileNotFoundError) as error:
            sys.exit(f"ERROR: cannot read the Chromium checkout at "
                     f"{chromium_src / repo}: {error}")
        prefix = f"{repo}/" if repo else ""
        lines += [(line[:3], prefix + line[3:].strip()) for line in out.splitlines() if line]

    modified = []
    untracked = []
    for status, path in lines:
        # Renames read "old -> new"; the new path is what matters.
        if " -> " in path:
            path = path.split(" -> ", 1)[1]
        if path == "tangent" or path.startswith("tangent/"):
            continue
        if status.startswith("??"):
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
        root / "tangent-chromium" / "patches" /
        "remove-first-run-surfaces.py",
        root / "tangent-chromium" / "patches" /
        "brand-tangent-menus-and-tray.py",
        root / "tangent-chromium" / "patches" /
        "style-tangent-pip.py",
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
    """Every tree link scripts/point-chromium-tree.py declares (TREE_LINKS).

    Maps the path under chromium/src to its checkout-relative source. Both
    halves matter. Exempting a destination by NAME alone says "a path called
    `tangent` is fine here" -- which is an invitation to point that name
    somewhere else. See verify_links().

    Read as a literal, not imported, for the same reason as wired_files().
    """
    script = root / "scripts" / "point-chromium-tree.py"
    if not script.is_file():
        return {}
    for node in ast.parse(script.read_text()).body:
        if (isinstance(node, ast.Assign)
                and any(isinstance(target, ast.Name)
                        and target.id == "TREE_LINKS"
                        for target in node.targets)):
            return dict(ast.literal_eval(node.value))
    return {}


def verify_links(root: Path,
                 chromium_src: Path,
                 links: dict[str, str]) -> list[str]:
    """Confirm each declared path is that symlink, pointing into THIS checkout.

    A name-only exemption is a supply-chain hole, not a convenience: replace
    `chromium/src/tangent` with a symlink to an uncommitted directory of
    modified C++ and every gate downstream stays green. The nested checkout
    reports it as untracked and the exemption discards it; the outer repository
    is clean because /chromium/ is gitignored; the release gateway then signs
    and ships code that its own receipt does not identify.

    So the exemption is conditional on the link being exactly what
    point-chromium-tree.py makes for this checkout: an absolute link to
    `<this checkout>/<source>`. Anything else -- a real directory, a dangling
    link, a link retargeted at another tree, or the shared tree currently
    serving another checkout -- is reported.
    """
    problems: list[str] = []
    for dest, source in sorted(links.items()):
        path = chromium_src / dest
        target = str(root / source)
        if not path.is_symlink():
            problems.append(
                f"{dest}: expected a symlink created by point-chromium-tree.py, "
                f"found {'a real path' if path.exists() else 'nothing'}")
            continue
        actual = os.readlink(path)
        if actual != target:
            problems.append(
                f"{dest}: symlink points at {actual!r}, but this checkout "
                f"needs {target!r}")
            continue
        if not path.resolve().is_dir():
            problems.append(f"{dest}: symlink resolves to nothing on disk")
    return problems


def linked_paths(root: Path) -> set[str]:
    """Paths point-chromium-tree.py materializes as symlinks into the tree.

    Branding is wired by SYMLINK, not by editing a stock file: Chromium
    resolves branded assets through literal directories named `tangent` at
    four fixed locations, and owning them as links keeps one owner and avoids
    committing binaries into the Chromium checkout. point-chromium-tree.py is
    therefore a wiring script too, and its targets are reproducible on any
    machine that runs it -- so they must not be reported as local-only edits.
    Without this the branding links and this gate flatly contradict each other,
    and the contradiction only appears once both exist.
    """
    return set(declared_links(root))


def pristine_files(chromium_src: Path, paths: set[str]) -> dict[str, bytes]:
    """HEAD's bytes for each of `paths` that exists there, in one git process.

    One `git show` per path costs ~40 ms each in a tree this size; the replay
    runs before every build (point-chromium-tree.py). A string literal in a
    wiring script can look path-like without being one of its edit targets,
    so paths absent from HEAD are simply left out. A path in a nested
    repository is read from that repository's HEAD.
    """
    by_repo: dict[str, list[tuple[str, str]]] = {}
    for path in sorted(paths):
        repo, inner = owning_repo(chromium_src, path)
        by_repo.setdefault(repo, []).append((path, inner))
    files: dict[str, bytes] = {}
    for repo, entries in by_repo.items():
        request = "".join(f"HEAD:{inner}\n" for _, inner in entries).encode()
        out = subprocess.run(
            ["git", "-C", str(chromium_src / repo), "cat-file", "--batch"],
            input=request, capture_output=True, check=True,
        ).stdout
        offset = 0
        for path, _ in entries:
            end = out.index(b"\n", offset)
            header = out[offset:end].split()
            offset = end + 1
            if len(header) != 3 or header[1] != b"blob":
                continue  # "<object> missing", or not a file
            size = int(header[2])
            files[path] = out[offset:offset + size]
            offset += size + 1
    return files


def replay_wiring(root: Path,
                  chromium_src: Path,
                  wired: set[str]) -> Path:
    """Runs the real wiring gateways over pristine HEAD files in a temp tree."""
    replay = Path(tempfile.mkdtemp(prefix="tangent-wiring-replay-"))
    try:
        for path, contents in pristine_files(chromium_src, wired).items():
            target = replay / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(contents)
        run_wiring_gateways(root, replay)
        return replay
    except Exception:
        shutil.rmtree(replay, ignore_errors=True)
        raise


def run_wiring_gateways(root: Path, tree: Path) -> None:
    """Runs both wiring gateways over `tree`, in the order a build does."""
    commands = [
        [
            sys.executable,
            str(root / "tangent-chromium" / "patches" / "apply-wiring.py"),
            str(tree),
        ],
        [
            sys.executable,
            str(root / "scripts" / "apply-chromium-compat.py"),
            str(tree),
        ],
    ]
    for command in commands:
        result = subprocess.run(command, capture_output=True, text=True)
        if result.returncode != 0:
            raise RuntimeError(
                f"wiring replay failed: {' '.join(command)}\n"
                f"{result.stdout}{result.stderr}"
            )


def normalized_contents(tools_root: Path,
                        chromium_src: Path,
                        path: str,
                        contents: bytes) -> bytes:
    """Canonicalizes formatter-only drift before the exact semantic compare.

    `tools_root` holds .depot_tools/: the directory beside the shared tree.
    """
    suffix = Path(path).suffix
    if suffix in {".cc", ".mm", ".h"}:
        clang_format = tools_root / ".depot_tools" / "clang-format"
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
    chromium_src = shared_chromium_dir(root) / "src"
    if not chromium_src.is_dir():
        print(f"ERROR: no Chromium checkout at {chromium_src}",
              file=sys.stderr)
        return 1

    wired = wired_files(root)
    nested = {owning_repo(chromium_src, path)[0] for path in wired} - {""}
    modified, untracked = checkout_stock_changes(chromium_src, nested)
    links = declared_links(root)
    linked = set(links)

    # Run BEFORE the exemptions below are applied: those exemptions are only
    # sound if each link is what it claims to be.
    link_problems = verify_links(root, chromium_src, links)
    if link_problems:
        print(
            "ERROR: a Tangent source/branding link is not what "
            "point-chromium-tree.py declares\n"
            "       for this checkout.\n"
            "       These paths are exempt from the divergence check below, so "
            "a substituted\n"
            "       link would put unreviewed code into a signed release under "
            "a receipt that\n"
            "       does not identify it.\n",
            file=sys.stderr,
        )
        for problem in link_problems:
            print(f"  - {problem}", file=sys.stderr)
        print("\n       Fix: point the shared tree at this checkout with "
              "./scripts/link-tangent.sh\n"
              "       (./scripts/build-chromium.sh does so before every build).",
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

    # depot_tools live beside the shared tree, not in every worktree.
    tools_root = chromium_src.parent.parent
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
                tools_root, chromium_src, path,
                (chromium_src / path).read_bytes()
            )
            != normalized_contents(
                tools_root, chromium_src, path, (replay / path).read_bytes()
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
