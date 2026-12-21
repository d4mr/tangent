#!/usr/bin/env python3
"""Fail if the Chromium checkout carries edits that this repo cannot reproduce.

`/chromium/` is gitignored. Our own code lives at `chromium/src/tangent`, a
symlink to `tangent-chromium/`, and is therefore tracked normally. But surgical
edits to stock Chromium live in subsystem diffs in tangent-chromium/patches.

Without this check a stock file could be edited, built against and tested
against while the edit exists on one machine only. That build passes there, and
the tracked half does not compile anywhere else.

The check performs that reproduce-from-pristine proof non-destructively. It
materializes only the series' stock paths from Chromium HEAD in a
temporary directory, applies the series there, and byte-compares every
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

from __future__ import annotations

import argparse
import ast
import re
import shutil
import subprocess
import sys
import tempfile
import os
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent / "lib"))
from patches import apply, owning_repo, targets as wired_files
from chromium_tree import shared_chromium_dir  # noqa: E402


def repo_root() -> Path:
    return Path(__file__).resolve().parent.parent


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


def declared_links(root: Path) -> dict[str, str]:
    """Every tree link scripts/point-chromium-tree.py declares (TREE_LINKS).

    Maps the path under chromium/src to its checkout-relative source. Both
    halves matter. Exempting a destination by NAME alone says "a path called
    `tangent` is fine here" -- which is an invitation to point that name
    somewhere else. See verify_links().

    Read the literal without executing the checkout being inspected.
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


def pristine_files(chromium_src: Path, paths: set[str],
                   ref: str | None = None) -> dict[str, bytes]:
    """HEAD's bytes for each of `paths` that exists there, in one git process.

    One `git show` per path costs ~40 ms each in a tree this size; the replay
    runs before every build (point-chromium-tree.py). A path in a nested
    repository is read from its HEAD for builds, or from the gitlink of an
    explicit revision for upgrade previews.
    """
    by_repo: dict[str, list[tuple[str, str]]] = {}
    for path in sorted(paths):
        repo, inner = owning_repo(chromium_src, path)
        by_repo.setdefault(repo, []).append((path, inner))
    files: dict[str, bytes] = {}
    for repo, entries in by_repo.items():
        revision = ref or "HEAD"
        if ref and repo:
            revision = subprocess.check_output(
                ["git", "-C", str(chromium_src), "rev-parse", "--verify",
                 "--end-of-options", f"{ref}:{repo}"], text=True).strip()
        request = "".join(f"{revision}:{inner}\n" for _, inner in entries).encode()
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
                  wired: set[str], *, ref: str | None = None,
                  verify_repeat: bool = False) -> Path:
    """Applies the patch series over pristine HEAD files in a temp tree."""
    replay = Path(tempfile.mkdtemp(prefix="tangent-wiring-replay-"))
    try:
        inventory = root / "docs/surfaces.md"
        handler = "chrome/browser/ui/autofill/autofill_bubble_handler.h"
        files = pristine_files(chromium_src, wired | ({handler} if inventory.exists() else set()), ref)
        if inventory.exists():
            check_autofill_inventory(files.get(handler, b"").decode(), inventory.read_text())
        for path in wired & files.keys():
            contents = files[path]
            target = replay / path
            target.parent.mkdir(parents=True, exist_ok=True)
            target.write_bytes(contents)
        apply(root, replay, pristine=True)
        if verify_repeat:
            once = {path: (replay / path).read_bytes() for path in wired}
            apply(root, replay)
            for path, data in once.items():
                if (replay / path).read_bytes() != data:
                    raise RuntimeError(f"second application changed {path}")
        return replay
    except Exception:
        shutil.rmtree(replay, ignore_errors=True)
        raise


def check_autofill_inventory(header: str, inventory: str) -> None:
    """Every desktop handler introduced by a Chromium roll needs a placement decision."""
    offers = set(re.findall(r"\bvirtual\s+AutofillBubbleBase\s*\*\s*(Show\w+)\s*\(", header))
    listed = set(re.findall(r"^\|[^\n]*?\|[^\n]*?\| `(Show\w+)`", inventory, re.M))
    if not offers or offers != listed:
        raise ValueError(f"Autofill inventory: missing {sorted(offers - listed)}, "
                         f"stale {sorted(listed - offers)}")


def split_pair_assertions(src: Path) -> list[str]:
    """Flag pair-only assertions in shared split paths during Chromium rolls."""
    tabs = src / "chrome/browser/ui/tabs"
    sessions = src / "components/sessions/core"
    paths = [
        tabs / "tab_strip_model.cc",
        *tabs.glob("split_tab_*.cc"),
        *sessions.glob("tab_restore_service_*.cc"),
        src / "chrome/browser/sessions/session_restore.cc",
    ]
    # Match assertions only. Pair-only menu operations legitimately check
    # for two members and decline a command on larger splits.
    assertion = re.compile(
        r"\bD?CHECK(?:_EQ)?\s*\(\s*"
        r"(?:tabs_in_split|split_tabs|tab_contents_list|split(?:\.|->)tabs|tabs|indices)"
        r"\s*\.size\(\)\s*(?:==|,)\s*2[uU]?\s*\)")
    failures = []
    for path in sorted(paths):
        if not path.exists() or path.name.endswith("test.cc"):
            continue
        source = path.read_text()
        for match in assertion.finditer(source):
            # Generic names like 'indices' also occur in unrelated functions.
            function = source[:match.start()].rsplit("\n}", 1)[-1]
            if "split" not in (function + match.group()).lower():
                continue
            line = source.count("\n", 0, match.start()) + 1
            failures.append(f"{path.relative_to(src)}:{line} assumes a split has two tabs")
    return failures


def main() -> int:
    root = repo_root()
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--replay-only", action="store_true",
                        help="Check a synced revision in scratch space and leave the live tree alone")
    parser.add_argument("--ref", help="Chromium ref for --replay-only (default HEAD)")
    parser.add_argument("chromium_src", nargs="?", type=Path,
                        default=shared_chromium_dir(root) / "src")
    args = parser.parse_args()
    if args.ref and not args.replay_only:
        parser.error("--ref requires --replay-only")
    chromium_src = args.chromium_src.resolve()
    if not chromium_src.is_dir():
        print(f"ERROR: no Chromium checkout at {chromium_src}",
              file=sys.stderr)
        return 1

    try:
        wired = wired_files(root)
        if args.replay_only:
            ref = args.ref or "HEAD"
            revision = subprocess.check_output(
                ["git", "-C", chromium_src, "rev-parse", "--verify",
                 "--end-of-options", f"{ref}^{{commit}}"], text=True).strip()
            replay = replay_wiring(root, chromium_src, wired, ref=revision, verify_repeat=True)
            shutil.rmtree(replay)
            print(f"Clean replay of {len(wired)} stock files at {ref}")
            return 0
    except (OSError, RuntimeError, ValueError, subprocess.SubprocessError) as error:
        sys.exit(f"Cannot replay Chromium patches: {error}")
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
            "       These files are modified but have no patch, so "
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
            "tangent-chromium/patches/,\n"
            "       or revert it. Then verify by reverting the file to pristine, "
            "re-running\n"
            "       the wiring, and confirming the diff comes back identical.",
            file=sys.stderr,
        )
        return 1

    replay = None
    try:
        replay = replay_wiring(root, chromium_src, wired, verify_repeat=True)
        # Compare every path the replay materialized, not only paths currently
        # reported modified. A missing wiring application leaves the local file
        # pristine and therefore absent from git status — exactly the
        # false-green this proof exists to catch.
        replayed = sorted(wired)
        mismatched = [
            path for path in replayed
            if not (chromium_src / path).is_file()
            or (chromium_src / path).read_bytes() != (replay / path).read_bytes()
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
            "\n       Fix: encode every hunk in the patch series or revert "
            "the local-only edits.",
            file=sys.stderr,
        )
        return 1

    pair_assertions = split_pair_assertions(chromium_src)
    if pair_assertions:
        for failure in pair_assertions:
            print(f"ERROR: {failure}", file=sys.stderr)
        return 1

    print(f"OK: {len(replayed)} wired stock Chromium file(s) exactly match "
          f"a pristine replay; {len(modified)} are locally modified")
    return 0


if __name__ == "__main__":
    sys.exit(main())
