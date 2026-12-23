#!/usr/bin/env python3
"""Exercise disposable, made-up data folders across two browser snapshots.

    profile_upgrade.py BEFORE CANDIDATE       both steps below, in a temporary folder
    profile_upgrade.py --write FOLDER BEFORE  fill folders with the old build, and keep them
    profile_upgrade.py --check FOLDER CANDIDATE [--back BEFORE]
                                              open copies of them with the new one

Snapshots are named by path or name. Each one runs from the checkout that built
it, so the two may come from different Chromium trees.
"""

from __future__ import annotations

import argparse
from collections import Counter
from contextlib import closing
import json
import os
import re
from pathlib import Path
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import xml.etree.ElementTree as ET

from lib import build_snapshot

ROOT = Path(__file__).resolve().parents[1]
# Each row has its own profile. Chromium's normal test launcher runs PRE_
# dependencies from the *same* executable, so select one process per leg.
SAVED = "TangentRestoreBrowserTest.SavedRowsAndFavoritesRoundTripExact"
DATA = "TangentProfileUpgradeTest.ProfileData"
# What people have, in tangent_profile_upgrade_browsertest.mm.
STEPS = "TangentProfileFoldersTest.DISABLED_"
STARTED = "UPGRADE started"
CACHES = {"Cache", "Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache", "ShaderCache",
          "GrShaderCache", "GraphiteDawnCache"}
# When something last happened, which any start may write again.
CLOCKS = re.compile(r" > active_time$|/DIPS > config$")


def pre(test: str) -> str:
    suite, name = test.split(".")
    return f"{suite}.PRE_{name}"


def check_result(report: Path, expected: str) -> None:
    # A misspelled filter or older binary with no such test can exit zero.
    cases = ET.parse(report).findall(".//testcase")
    if len(cases) == 1:
        case = cases[0]
        actual = f"{case.get('classname')}.{case.get('name')}"
        if (actual == expected and case.get("status") == "run"
                and case.get("result") == "completed"
                and not any(case.find(tag) is not None
                            for tag in ("skipped", "failure", "error"))):
            return
    raise RuntimeError(f"Expected exactly one passing test: {expected}")


def command(snapshot: Path) -> tuple[Path, dict]:
    """A snapshot's own checkout and Chromium tree run it."""
    try:
        checkout = Path(build_snapshot.read_manifest(snapshot)["checkout"])
    except (build_snapshot.SnapshotError, OSError, KeyError):
        checkout = ROOT
    return (checkout / "scripts/test-browser.sh",
            {"TANGENT_CHROMIUM_DIR": str(snapshot.parents[2])} if snapshot.is_absolute() else {})


def find(name: str) -> Path:
    path = Path(name)
    if path.is_absolute():
        build_snapshot.read_manifest(path)
        return path.resolve()
    return build_snapshot.resolve(ROOT, name)


def launch(snapshot: Path, profile: Path, test: str, report: Path, env: dict) -> None:
    print(f"{snapshot.name}  {test}", flush=True)
    script, more = command(snapshot)
    env = {**env, **more}
    args = [script, snapshot,
            "--single-process-tests", f"--user-data-dir={profile}",
            f"--gtest_filter={test}", f"--gtest_output=xml:{report}"]
    # Bound cold starts as well as test bodies. Terminate only the isolated
    # test process group before the temporary profile can be reclaimed.
    with subprocess.Popen(args, env=env, start_new_session=True) as process:
        try:
            code = process.wait(timeout=480)
        except (subprocess.TimeoutExpired, KeyboardInterrupt):
            os.killpg(process.pid, signal.SIGKILL)
            raise
    if code:
        raise RuntimeError(f"{test} exited with {code}")
    check_result(report, test)


def revision(snapshot: Path) -> str:
    manifest = build_snapshot.read_manifest(snapshot)
    if manifest["dirty"]:
        raise RuntimeError(f"Uncommitted snapshot: {snapshot.name}")
    print(f"{snapshot.name}  {manifest['head']}", flush=True)
    return manifest["head"]


def exercise(before: Path, candidate: Path) -> None:
    if before == candidate or revision(before) == revision(candidate):
        raise RuntimeError("Select two different browser revisions for an upgrade")
    env = dict(os.environ, TANGENT_TEST_DISPLAY="offscreen",
               TANGENT_UPGRADE_FROM=str(before), TANGENT_UPGRADE_TO=str(candidate))
    for test, seed, first, oracle in (
        (SAVED, pre(SAVED), SAVED, "TangentSavedRestartOracle.txt"),
        (DATA, pre(pre(DATA)), pre(DATA), "TangentUpgradeExtension.txt"),
    ):
        with tempfile.TemporaryDirectory(prefix="tangent-upgrade-") as directory:
            root = Path(directory).resolve()
            profile = root / "profile"
            profile.mkdir()
            original = None
            original_directory = None
            for leg, (snapshot, name) in enumerate(
                    ((before, seed), (candidate, first), (candidate, test))):
                launch(snapshot, profile, name, root / f"{leg}.xml", env)
                directories = [p for p in profile.iterdir() if p.is_dir() and
                               re.fullmatch(r"[0-9a-f]{8}(?:-[0-9a-f]{4}){3}-[0-9a-f]{12}", p.name)]
                if len(directories) != 1 or (leg and directories[0] != original_directory):
                    raise RuntimeError(f"{name} lost or replaced the profile directory")
                original_directory = directories[0]
                identity = (original_directory / oracle).read_bytes()
                if not identity.strip() or (leg and identity != original):
                    raise RuntimeError(f"{name} lost or replaced the original IDs")
                original = identity
                prefs = json.loads((original_directory / "Secure Preferences").read_bytes())
                if prefs.get("prefs", {}).get("preference_reset_time"):
                    raise RuntimeError(f"{name} reset protected preferences")


# ---- Whole folders ----


def clone(source: Path, target: Path) -> None:
    """Copy on write, and with the file times that Chromium looks at."""
    if target.exists():
        shutil.rmtree(target)
    subprocess.run(["cp", "-Rcp", source, target], check=True)


def flat(value, path="") -> dict:
    """Every value of nested JSON by its path. A list's rows are named by their own ID if they have one."""
    if isinstance(value, dict) and value:
        rows = [(str(key), one) for key, one in value.items()]
    elif isinstance(value, list) and value:
        # Texts that come sorted, and visits with their time in them, have no order of their own.
        texts = all(isinstance(one, str) for one in value)
        loose = texts and (len(value) > 1 and value == sorted(value) or path.endswith("history"))
        seen: Counter = Counter()
        rows = []
        for place, one in enumerate(value):
            if loose:
                rows.append((f"{one}#{seen[one]}", "is there"))
                seen[one] += 1
            elif isinstance(one, dict) and "id" in one:
                rows.append((f"{one['id']}", {**one, "place": place}))
            else:
                rows.append((str(place), one))
    else:
        return {path: value}
    return {place: one for name, row in rows
            for place, one in flat(row, f"{path} > {name}" if path else name).items()}


def difference(before, after) -> dict:
    """Path: (before, after). None: it isn't there."""
    old, new = flat(before), flat(after)
    return {path: (old.get(path), new.get(path)) for path in {**old, **new}
            if old.get(path) != new.get(path)}


def tables(folder: Path) -> dict:
    """Rows of each table of each SQLite database, counted. Reads a copy, because opening one writes to it."""
    found = {}
    with tempfile.TemporaryDirectory(prefix="databases-", dir=folder.parent) as directory:
        copy = Path(directory) / "copy"
        clone(folder, copy)
        for path in sorted(p for p in copy.rglob("*") if p.is_file() and not p.is_symlink()):
            # A cache is filled again. Closing a database takes its journal away.
            if CACHES.intersection(path.relative_to(copy).parts) or not path.exists():
                continue
            with path.open("rb") as file:
                if file.read(16) != b"SQLite format 3\0":
                    continue
            name = str(path.relative_to(copy))
            with closing(sqlite3.connect(path)) as db:
                db.text_factory = bytes
                good, = db.execute("PRAGMA integrity_check").fetchone()
                if good != b"ok":
                    raise RuntimeError(f"{name} is damaged: {good!r}")
                names = [n.decode() for n, in db.execute(
                    "SELECT name FROM sqlite_master WHERE type = 'table'")]
                for table in names:
                    quoted = table.replace('"', '""')
                    try:
                        cursor = db.execute(f'SELECT * FROM "{quoted}"')
                    except sqlite3.OperationalError:
                        continue  # belongs to a module that only Chromium has
                    columns = [c[0] for c in cursor.description]
                    # By name, so that a new column doesn't make every row another one.
                    found[f"{name} > {table}"] = (columns, list(cursor))
    return found


def lost_rows(before: dict, after: dict) -> dict:
    """Table: how many of its rows aren't there afterwards, over the columns that both have."""
    lost = {}
    for table, (columns, rows) in before.items():
        if table not in after:
            lost[table] = f"the table is gone, with {len(rows)} rows"
            continue
        other, now = after[table]
        both = [c for c in columns if c in other]
        gone = [c for c in columns if c not in other]

        def cut(names, all_rows):
            at = [names.index(c) for c in both]
            return Counter(tuple(row[i] for i in at) for row in all_rows)

        missing = sum((cut(columns, rows) - cut(other, now)).values())
        if missing or gone:
            lost[table] = (f"{missing} of {len(rows)} rows are gone or changed"
                           + (f", without the columns {', '.join(gone)}" if gone else ""))
    return lost


def rows(change) -> int:
    """The number that a line of lost_rows starts with."""
    found = re.match(r"\d+", change) if isinstance(change, str) else None
    return int(found[0]) if found else 0


def settings(folder: Path) -> dict:
    """The files with settings, whole. Chromium's own signatures of them don't count."""
    found = {}
    for path in [folder / "Local State", *sorted(folder.glob("*/Preferences")),
                 *sorted(folder.glob("*/Secure Preferences"))]:
        if path.exists():
            values = json.loads(path.read_bytes())
            values.pop("protection", None)
            found[str(path.relative_to(folder))] = values
    return found


def storage(folder: Path) -> list:
    """The names of the folders that hold what sites keep. They are written from the origin."""
    return sorted(str(p.relative_to(folder)) for kind in
                  ("IndexedDB", "WebStorage", "File System", "Service Worker", "Local Storage",
                   "Local Extension Settings", "Sync Extension Settings", "Extensions")
                  for base in folder.glob(f"*/{kind}") for p in [base, *base.glob("*"), *base.glob("*/*")]
                  if p.is_dir())


def content(folder: Path) -> dict:
    return {"tables": tables(folder), "settings": settings(folder), "storage": storage(folder)}


def changes(before: dict, after: dict) -> dict:
    """What isn't as before with the browser closed."""
    return {**{f"table {k}": v for k, v in lost_rows(before["tables"], after["tables"]).items()},
            **{f"setting {k}": v for k, v in difference(before["settings"], after["settings"]).items()
               if v[0] is not None},
            **{f"folder {name}": "is gone" for name in
               sorted(set(before["storage"]) - set(after["storage"]))}}


class Folders:
    """`kept` holds one data folder, `files` what it has outside of itself. Every start is at the same place, `profile`,
    as people's folders don't move either."""

    def __init__(self, root: Path):
        self.root = root.resolve()
        self.kept, self.profile = self.root / "kept", self.root / "profile"
        self.files, self.logs = self.root / "files", self.root / "logs"
        self.other: Path | None = None  # the other build, which no clean-up may take meanwhile

    def start(self, snapshot: Path, step: str, name: str, kill=None) -> dict | None:
        """One start of a browser over `profile`. `kill`: seconds after it has started, or before that if negative."""
        print(f"{snapshot.name}  {name}", flush=True)
        self.logs.mkdir(exist_ok=True)
        report, result = self.root / f"{name}.json", self.logs / f"{name}.xml"
        report.unlink(missing_ok=True)
        result.unlink(missing_ok=True)
        script, more = command(snapshot)
        args = [script, snapshot, "--single-process-tests", f"--user-data-dir={self.profile}",
                f"--gtest_filter={STEPS}{step}", "--gtest_also_run_disabled_tests",
                f"--gtest_output=xml:{result}", f"--tangent-upgrade-report={report}",
                f"--tangent-upgrade-files={self.files}", "--test-launcher-timeout=900000",
                "--ui-test-action-timeout=120000", "--ui-test-action-max-timeout=600000"]
        env = dict(os.environ, **more, TANGENT_TEST_DISPLAY="offscreen", TANGENT_UPGRADE_TO=str(snapshot),
                   TANGENT_UPGRADE_FROM=str(self.other or snapshot))
        opened = self.profile / "SingletonLock"
        with (self.logs / f"{name}.log").open("w") as log, subprocess.Popen(
                args, env=env, start_new_session=True, stdout=subprocess.PIPE,
                stderr=subprocess.STDOUT, text=True, errors="replace") as process:
            started = threading.Event()

            def follow():
                for line in process.stdout:
                    log.write(line)
                    log.flush()
                    if line.startswith(STARTED):
                        started.set()

            thread = threading.Thread(target=follow)
            thread.start()
            limit = time.monotonic() + 900
            try:
                if kill is not None:
                    # Before the test begins: from the moment the browser holds the folder.
                    while not (os.path.lexists(opened) if kill < 0 else started.is_set()):
                        if process.poll() is not None or time.monotonic() > limit:
                            raise RuntimeError(f"{name} ended before it could be killed")
                        time.sleep(0.01)
                    time.sleep(abs(kill))
                    if process.poll() is not None:
                        raise RuntimeError(f"{name} ended before it could be killed")
                    os.killpg(process.pid, signal.SIGKILL)
                    process.wait()
                    return None
                code = process.wait(timeout=limit - time.monotonic())
            except BaseException:
                if process.poll() is None:
                    os.killpg(process.pid, signal.SIGKILL)
                raise
            finally:
                thread.join(timeout=20)
        if code:
            raise RuntimeError(f"{name} exited with {code}, see {self.logs / name}.log")
        check_result(result, STEPS + step)
        return json.loads(report.read_text())

    def write(self, old: Path) -> None:
        if self.kept.exists():
            raise RuntimeError(f"{self.root} is filled already")
        self.files.mkdir(parents=True)
        for version in (2, 3):
            folder = self.files / f"unpacked-{version}"
            folder.mkdir()
            action = "action" if version == 3 else "browser_action"
            (folder / "manifest.json").write_text(json.dumps({
                "manifest_version": version, "name": f"Unpacked {version}", "version": f"{version}.1",
                "permissions": ["storage"], action: {"default_title": f"Unpacked {version}"},
                "background": {"service_worker": "background.js"} if version == 3
                else {"scripts": ["background.js"], "persistent": True}}))
            (folder / "background.js").write_text("// nothing\n")
            (folder / "check.html").write_text("<!doctype html><title>Check</title>\n")
        self.profile.mkdir()
        self.start(old, "Write", "written")
        clone(self.profile, self.kept)
        (self.root / "from.json").write_text(json.dumps(build_snapshot.read_manifest(old), indent=1))
        self.restart(old)

    def restart(self, old: Path) -> None:
        """What a restart changes by itself, without any update."""
        clone(self.kept, self.profile)
        self.start(old, "Read", "old-first")
        before = content(self.kept)
        (self.root / "old-closed.json").write_text(json.dumps(changes(before, content(self.profile)), indent=1))
        self.start(old, "Read", "old-second")
        shutil.rmtree(self.profile)

    def written_visits(self, report: dict) -> dict:
        """The report without the visits that its own start made: tabs that come back load their pages."""
        for profile, data in report["data"].items():
            path = self.kept / profile / "History"
            if path.exists():
                with closing(sqlite3.connect(path.as_uri() + "?mode=ro&immutable=1", uri=True)) as db:
                    last, = db.execute("SELECT max(visit_time) FROM visits").fetchone()
                data["history"] = [row for row in data["history"] if int(row.split(" ")[1]) <= (last or 0)]
        return report

    def read(self, name: str):
        return json.loads((self.root / f"{name}.json").read_text())


    def check(self, new: Path, back: Path | None) -> bool:
        """True: nothing is lost, and nothing changes that a restart of the old build doesn't change too."""
        self.other = back
        before = self.written_visits(self.read("old-first"))
        usual = set(difference(before, self.read("old-second")))
        closed = content(self.kept)
        usual_closed = json.loads((self.root / "old-closed.json").read_text())
        faults, answers = {}, {}

        def compare(name: str, expected: dict, got: dict) -> None:
            answers[name] = got
            faults[name] = {path: pair for path, pair in difference(expected, got).items()
                            if path not in usual
                            # A tab that comes back loads its page, which is one more visit.
                            and not (pair[0] is None and " > history > https://tabs.test/" in path)}

        def fresh() -> None:
            clone(self.kept, self.profile)

        fresh()
        compare("first start", before, self.start(new, "Read", "new-first"))
        faults["closed"] = {k: v for k, v in changes(closed, content(self.profile)).items()
                            if not CLOCKS.search(k) and not self.version_only(v, new)
                            and (k not in usual_closed or rows(v) > 2 * rows(usual_closed[k]) + 5)}
        compare("second start", before, self.start(new, "Read", "new-second"))
        used = self.start(new, "Use", "new-used")
        # Something new is next to the old things, and at its place among them.
        faults["used"] = {path: pair for path, pair in difference(before, used).items()
                          if path not in usual and pair[1] is None}
        if back:
            # As the new build finds it itself: a page that isn't loaded again yet says less than one that is.
            used = self.start(new, "Read", "new-settled")
            try:
                compare("back", used, self.start(back, "Read", "back"))
                # And forward again, as with the next update.
                compare("forward again", used, self.start(new, "Read", "forward"))
            except (RuntimeError, subprocess.TimeoutExpired) as error:
                faults["back"] = {"the old build": ("opens it", str(error))}

        # Forced to quit as soon as it holds the folder, a little later, and when the windows are there.
        for number, kill in enumerate((-0.01, -0.4, -1.5, 0.01, 2)):
            name = f"killed-{number}"
            fresh()
            try:
                self.start(new, "Read", name, kill)
                compare(f"killed {number}", before, self.start(new, "Read", f"{name}-after"))
            except (RuntimeError, subprocess.TimeoutExpired) as error:
                faults[f"killed {number}"] = {"the start": ("works", str(error))}
        shutil.rmtree(self.profile)
        (self.root / "faults.json").write_text(json.dumps(faults, indent=1, ensure_ascii=False))
        self.table(before, answers, faults)
        return not any(faults.values())

    def version_only(self, change, new: Path) -> bool:
        """A setting that names the version of the browser which wrote it."""
        versions = [manifest.get("inputs", {}).get("chromium") for manifest in
                    (self.read("from"), build_snapshot.read_manifest(new))]
        return (all(versions) and isinstance(change, tuple)
                and str(change[0]).replace(*versions) == str(change[1]) != str(change[0]))

    @staticmethod
    def table(before: dict, answers: dict, faults: dict) -> None:
        def kind(path: str) -> str:
            parts = path.split(" > ")
            return parts[2] if parts[0] == "data" and len(parts) > 2 else parts[0]

        def amounts(report: dict) -> Counter:
            return Counter(kind(path) for path in flat(report))

        columns = [name for name in ("first start", "second start", "back") if name in answers]
        count = {name: amounts(answers[name]) for name in columns}
        print("| kind of data | before | " + " | ".join(columns) + " | not as before |")
        print("|" + "---|" * (len(columns) + 3))
        for name, amount in amounts(before).items():
            wrong = sum(kind(path) == name for leg in columns for path in faults[leg])
            print(f"| {name} | {amount} | " + " | ".join(str(count[c][name]) for c in columns)
                  + f" | {wrong or 'nothing'} |")
        for leg, found in faults.items():
            print(f"\n{leg}: {len(found) or 'no'} differences")
            for path, pair in list(found.items())[:40]:
                print(f"  {path[:300]}: {str(pair)[:300]}")


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("snapshots", nargs="+", metavar="SNAPSHOT")
    only = parser.add_mutually_exclusive_group()
    only.add_argument("--write", type=Path, metavar="FOLDER")
    only.add_argument("--check", type=Path, metavar="FOLDER")
    parser.add_argument("--back", metavar="SNAPSHOT", help="with --check: then open them with this one")
    args = parser.parse_args()
    if len(args.snapshots) != (1 if args.write or args.check else 2):
        parser.error("name one snapshot with --write or --check, and two without")
    try:
        chosen = [find(name) for name in args.snapshots]
        for snapshot in chosen:
            revision(snapshot)
        if args.write:
            Folders(args.write).write(*chosen)
            print(f"The old build filled {args.write}")
            return 0
        if args.check:
            if not Folders(args.check).check(*chosen, find(args.back) if args.back else None):
                raise RuntimeError("Not everything is as before")
        else:
            exercise(*chosen)
            with tempfile.TemporaryDirectory(prefix="tangent-folders-") as directory:
                folders = Folders(Path(directory) / "folders")
                folders.write(chosen[0])
                if not folders.check(chosen[1], chosen[0]):
                    raise RuntimeError("Not everything is as before")
    except (build_snapshot.SnapshotError, OSError, KeyError, ValueError, sqlite3.Error,
            RuntimeError, ET.ParseError, subprocess.SubprocessError) as error:
        print(f"Profile upgrade failed: {error}", file=sys.stderr)
        return 1
    print("PASS: everything in the made-up folders survived")
    return 0


if __name__ == "__main__":
    sys.exit(main())
