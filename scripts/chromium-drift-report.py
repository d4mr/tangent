#!/usr/bin/env python3
"""Report every Tangent wiring anchor that no longer matches a Chromium tree.

The wiring gateways (`tangent-chromium/patches/apply-wiring.py`, its two
chained removal passes, and `scripts/apply-chromium-compat.py`) stop at the
FIRST anchor that does not match. That is the right behaviour for a gateway --
upstream drift must never be skipped -- but it turns a milestone bump into
dozens of fix/re-run/fail cycles. This report runs the same tuples, in the same
order, over a pristine copy of the wired stock files and records every failure
instead of stopping, so the whole re-anchoring job is visible up front.

Two failure modes that a single replay cannot see are checked too. A tuple
whose marker ALREADY occurs in the pristine file is reported: the gateway
treats it as applied and silently skips the edit, so the anchor may still
match while the edit never happens. And the whole chain is replayed a second
time over its own output: every gateway must then report already-applied and
change nothing, which is the idempotence `apply-wiring.py` promises.

Nothing is written to the checkout. Files are materialized from a git ref of
the Chromium checkout (default HEAD, i.e. pristine upstream) into a temporary
directory, exactly as `check-wiring-complete.py` replays the wiring.

Usage:
    scripts/chromium-drift-report.py [--ref REF] [chromium-src]

Exit status is 0 when every tuple applies, 1 when any drifted. For each drift
it prints the anchor lines that no longer occur verbatim in the new file, which
is usually the whole diagnosis: a renamed symbol, a reflowed call, a moved
block. A compat backport whose text upstream has removed is reported as
DROPPABLE: the pin now contains the fix and the backport should be deleted.
"""

import argparse
import importlib.util
import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
sys.path.insert(0, str(ROOT / "scripts" / "lib"))
from chromium_tree import shared_chromium_dir  # noqa: E402
PATCHES = ROOT / "tangent-chromium" / "patches"


def load(name: str, path: Path):
    spec = importlib.util.spec_from_file_location(name, path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Report:
    def __init__(self, tree: Path):
        self.tree = tree
        self.drifts: list[str] = []
        self.notes: list[str] = []
        self.pristine: dict[str, str] = {}

    def drift(self, gateway: str, relative: str, detail: str, anchor: str = ""):
        lines = [f"[{gateway}] {relative}: {detail}"]
        path = self.tree / relative
        if anchor and path.is_file():
            text = path.read_text()
            missing = [
                line for line in anchor.splitlines()
                if line.strip() and line not in text
            ]
            if missing:
                lines.append("    anchor lines absent from the new file:")
                lines.extend(f"      | {line}" for line in missing[:12])
                if len(missing) > 12:
                    lines.append(f"      | ... {len(missing) - 12} more")
            else:
                lines.append("    every anchor line still exists; the block "
                             "was reordered, split, or interleaved")
        self.drifts.append("\n".join(lines))

    def note(self, message: str):
        self.notes.append(message)


def materialize(chromium_src: Path, ref: str, tree: Path) -> set[str]:
    checker = load("check_wiring_complete", ROOT / "scripts" /
                   "check-wiring-complete.py")
    present: set[str] = set()
    pins: dict[str, str] = {}
    for relative in sorted(checker.wired_files(ROOT)):
        repo, inner = checker.owning_repo(chromium_src, relative)
        if repo and repo not in pins:
            # A nested repository is read at the commit `ref` pins it to
            # (its gitlink), which gclient sync has fetched for a synced ref.
            pins[repo] = subprocess.run(
                ["git", "-C", str(chromium_src), "rev-parse", f"{ref}:{repo}"],
                capture_output=True, text=True, check=False).stdout.strip()
        blob = subprocess.run(
            ["git", "-C", str(chromium_src / repo), "show",
             f"{pins[repo]}:{inner}" if repo else f"{ref}:{relative}"],
            capture_output=True,
            check=False,
        )
        if blob.returncode != 0:
            continue
        target = tree / relative
        target.parent.mkdir(parents=True, exist_ok=True)
        target.write_bytes(blob.stdout)
        present.add(relative)
    return present


def run_wiring(report: Report, present: set[str]):
    wiring = load("apply_wiring", PATCHES / "apply-wiring.py")
    tree = report.tree

    for patch_name, _marker_path, _marker in wiring.PATCHES:
        result = subprocess.run(
            ["git", "apply", "--check", "--whitespace=nowarn",
             str(PATCHES / patch_name)],
            cwd=tree, capture_output=True, text=True)
        if result.returncode != 0:
            report.drift("apply-wiring PATCHES", patch_name,
                         result.stderr.strip() or "does not apply")

    for relative, old_text, new_text in wiring.TRANSITIONS:
        path = tree / relative
        if relative not in present:
            continue
        text = path.read_text()
        # The gateway's own rule, not a copy of it: a transition whose
        # replacement contains its old text (an include added after another)
        # is settled once the replacement is present. Testing only for the
        # old text applied it again on the second pass, and reported the
        # gateway as non-idempotent when it was not.
        if not wiring.transition_settled(text, old_text, new_text):
            path.write_text(text.replace(old_text, new_text, 1))

    for relative, anchor, insertion, marker in wiring.EDITS:
        path = tree / relative
        if relative not in present:
            report.drift("apply-wiring", relative,
                         "file does not exist at this ref (moved or deleted)")
            continue
        if marker in report.pristine.get(relative, ""):
            report.drift("apply-wiring", relative,
                         f"marker already occurs in the pristine file, so "
                         f"the edit is silently skipped "
                         f"(marker {marker[:70]!r})")
            continue
        text = path.read_text()
        if marker in text:
            continue
        count = text.count(anchor)
        if count == 0:
            report.drift("apply-wiring", relative,
                          f"anchor not found (marker {marker[:70]!r})", anchor)
            continue
        if count > 1:
            report.note(f"[apply-wiring] {relative}: anchor occurs {count} "
                        f"times; the first is edited "
                        f"(marker {marker[:70]!r})")
        path.write_text(text.replace(anchor, insertion, 1))


def run_removal(report: Report, script: str, present: set[str]):
    module = load(script.replace("-", "_"), PATCHES / script)
    gateway = script.removesuffix(".py")

    def guard(name: str, describe):
        original = getattr(module, name, None)
        if original is None:
            return

        def wrapped(root, relative, *args):
            if relative not in present:
                report.drift(gateway, relative,
                             "file does not exist at this ref "
                             "(moved or deleted)")
                return
            try:
                original(root, relative, *args)
            except RuntimeError as error:
                report.drift(gateway, relative, str(error).splitlines()[0][:200],
                             describe(*args))
        setattr(module, name, wrapped)

    guard("replace_exact", lambda old, new, marker: old)
    guard("remove_exact_span", lambda start, end, *_: start + "\n" + end)
    guard("remove_exact_range", lambda start, end, *_: start + "\n" + end)
    guard("normalize_single_include", lambda include, after: include + after)

    saved_argv = sys.argv
    sys.argv = [script, str(report.tree)]
    try:
        with open(os.devnull, "w") as quiet:
            saved_stdout = sys.stdout
            sys.stdout = quiet
            try:
                module.main()
            finally:
                sys.stdout = saved_stdout
    finally:
        sys.argv = saved_argv


def run_compat(report: Report):
    compat = load("apply_chromium_compat", ROOT / "scripts" /
                  "apply-chromium-compat.py")
    original = compat.remove_exact

    def wrapped(path, text, description):
        applied = original(path, text, description)
        if not applied:
            report.note(f"[apply-chromium-compat] DROPPABLE: {description} -- "
                        f"{path.relative_to(report.tree)} no longer contains "
                        f"the text it removes; the pin includes the fix")
        return applied

    compat.remove_exact = wrapped
    saved_argv, saved_stdout = sys.argv, sys.stdout
    sys.argv = ["apply-chromium-compat.py", str(report.tree)]
    try:
        with open(os.devnull, "w") as quiet:
            sys.stdout = quiet
            if compat.main() != 0:
                report.drift("apply-chromium-compat", "",
                             "a backport's target file is missing at this ref")
    finally:
        sys.argv, sys.stdout = saved_argv, saved_stdout


def snapshot(tree: Path, present: set[str]) -> dict[str, str]:
    return {relative: (tree / relative).read_text() for relative in present}


def run_chain(report: Report, present: set[str]):
    run_wiring(report, present)
    run_removal(report, "remove-profile-signin-sync-surfaces.py", present)
    run_removal(report, "remove-bookmark-ntp-download-surfaces.py", present)
    run_removal(report, "remove-first-run-surfaces.py", present)
    run_removal(report, "brand-tangent-menus-and-tray.py", present)
    run_compat(report)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("chromium_src", nargs="?",
                        default=str(shared_chromium_dir(ROOT) / "src"))
    parser.add_argument("--ref", default="HEAD",
                        help="git ref of the Chromium checkout to test "
                             "(default: HEAD, the pristine pinned tree)")
    args = parser.parse_args()
    chromium_src = Path(args.chromium_src).resolve()
    if not (chromium_src / ".git").exists():
        print(f"ERROR: no Chromium git checkout at {chromium_src}",
              file=sys.stderr)
        return 2

    tree = Path(tempfile.mkdtemp(prefix="tangent-drift-"))
    try:
        present = materialize(chromium_src, args.ref, tree)

        report = Report(tree)
        report.pristine = snapshot(tree, present)
        run_chain(report, present)

        # Idempotence: a clean first pass must leave a tree the same chain
        # recognizes as fully applied. Only meaningful when nothing drifted.
        if not report.drifts:
            wired = snapshot(tree, present)
            second = Report(tree)
            run_chain(second, present)
            for drift in second.drifts:
                report.drift("second pass", "", drift)
            for relative, text in snapshot(tree, present).items():
                if text != wired[relative]:
                    report.drift("second pass", relative,
                                 "re-running the chain over its own output "
                                 "changed this file; some tuple is not "
                                 "idempotent")
    finally:
        shutil.rmtree(tree, ignore_errors=True)

    for note in report.notes:
        print(f"note: {note}")
    if report.notes:
        print()
    for drift in report.drifts:
        print(drift)
        print()
    print(f"{len(report.drifts)} drifted tuple(s), {len(report.notes)} note(s) "
          f"against {args.ref} of {chromium_src}")
    return 1 if report.drifts else 0


if __name__ == "__main__":
    sys.exit(main())
