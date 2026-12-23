#!/usr/bin/env python3
"""Two real browsers that share an account, as people use it.

    scripts/test-sync-devices.py <tangent_browser_tests> <UI library of a lab build>

Use --only passwords for the short local password suite. It uses the test
Worker's upload receipts and suspends the local server during offline edits.

Starts a server on this computer. With SYNC_SERVER, SYNC_HOOKS, SYNC_HOOKS_KEY
and SYNC_EMAILS it uses the one that's deployed there, like the tests in
sync/server. The library must be built for the same server. See
tangent-chromium/browser/test/tangent_sync_devices_browsertest.mm.
"""

import argparse
import base64
from contextlib import closing
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
import sqlite3
import subprocess
import sys
import tempfile
import threading
import time
import urllib.error
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
LOCAL = "http://127.0.0.1:53613"
# Each part has new devices and an account of its own. The browsers start again
# for each round, with what they had. An upper case one ends by itself, and
# leaves this request to remove its data.
PARTS = {
    "passwords": (("Passwords", "ab", None), ("PasswordOffline", "ab", None),
                  ("PasswordProfiles", "ab", None), ("PasswordAfterProfileRemoval", "ab", None),
                  ("PasswordForms", "ab", None),
                  ("PasswordQuit", "ab", None), ("PasswordReturn", "ab", None),
                  ("PasswordSeed", "ab", None), ("PasswordRestart", "ab", None),
                  ("PasswordEmpty", "ab", None), ("PasswordBulk", "ab", None)),
    "forms": tuple(("Forms" + step, "ab", None) for step in
                   ("", "Quit", "Return", "Seed", "Restart", "Empty", "Bulk")),
    "addresses": tuple(("Addresses" + step, "ab", None) for step in
                       ("", "Quit", "Return", "Seed", "Restart", "Empty", "Bulk")),
    "history": tuple(("History" + step, "ab", None) for step in
                     ("", "Quit", "Return", "Bulk", "OnExit", "HungServer")),
    "settings": (("Settings", "ab", None),),
    "payments": (("PaymentDefaults", "ab", None), ("Payments", "ab", None),
                 ("PaymentFailure", "ab", None)),
    "services": (("Services", "ab", None), ("ServiceReplacement", "ab", None),
                 ("ServicePause", "ab", None), ("ServiceReturn", "ab", None)),
    "cookies": (("CookieEvents", "ab", None), ("CookieRate", "ab", None)),
    "tabs": (("NamedSplit", "ab", None),),
    "devices": (("DeviceList", "ab", None),),
    "archived": (("Archived", "ab", None), ("ArchivedReturn", "ab", None)),
    "bookmarks": (("BookmarkMove", "ab", None),),
    "sync": (("First", "ab", None), ("Again", "ab", None), ("Reset", "ab", None)),
    "removal": (("Remove", "Ab", "signed out\n"), ("New", "Ab", "confirmed\n"),
                ("Resume", "A", "signed out\n"), ("Clean", "Ab", "signed out\n")),
}


class Server:
    """The one on this computer, or the one at SYNC_SERVER."""

    def __init__(self, keep):
        self.process = None
        self.url = os.environ.get("SYNC_SERVER", LOCAL).rstrip("/")
        self.hooks = os.environ.get("SYNC_HOOKS", f"{self.url}/test")
        self.key = os.environ.get("SYNC_HOOKS_KEY", "")
        self.keep = keep
        self.new_account()
        if "SYNC_SERVER" not in os.environ:
            self.start()

    def start(self):
        self.process = subprocess.Popen(
            ["node", "test/local.ts"], cwd=ROOT / "sync/server", text=True,
            env=dict(os.environ, PORT="53613", SYNC_KEEP=str(self.keep)),
            stdout=subprocess.PIPE,
            start_new_session=True,
        )
        if LOCAL not in self.process.stdout.readline():
            raise RuntimeError("The local server didn't start")

    def new_account(self):
        name = secrets.token_hex(8)
        self.email = os.environ.get("SYNC_EMAILS", "*@example.com").replace("*", name)
        self.used = 0

    def codes(self):
        request = urllib.request.Request(
            f"{self.hooks}/mail", json.dumps({"to": self.email}).encode(),
            {"authorization": f"Bearer {self.key}", "user-agent": "Tangent-tests/1"},
        )
        try:
            with urllib.request.urlopen(request, timeout=20) as response:
                mails = json.load(response)
        except OSError as error:
            if isinstance(error, urllib.error.HTTPError) and error.code < 500:
                raise
            return []  # out of reach for now, so ask again
        return [code for mail in mails
                for code in re.findall(r"(?m)^([0-9]{6})$", mail["text"])]

    def hook(self, name):
        with urllib.request.urlopen(f"{self.hooks}/{name}", b"{}", timeout=10) as reply:
            return json.load(reply)

    def uploads(self, root, kind="password"):
        # Only the client knows which opaque record IDs belong to this kind.
        # Read just those IDs, never the sealed records or the session.
        ids = set()
        for device in ("device-a", "device-b"):
            database, = (root / device / "Tangent Sync").glob("*.sqlite")
            with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
                for record, in db.execute("SELECT id FROM items WHERE kind = ?", (kind,)):
                    ids.add(base64.urlsafe_b64encode(record).decode().rstrip("="))
        if not ids:
            raise RuntimeError("No record IDs to check")
        return [post for post in self.hook("upload-attempts") if ids.intersection(post["ids"])]

    def answer(self, what, root, browsers):
        """None: not yet."""
        if what == "new account":
            self.new_account()
            return self.email
        if what == "code":
            codes = self.codes()
            if len(codes) <= self.used:
                return None
            self.used = len(codes)
            return codes[-1]
        if "SYNC_SERVER" in os.environ:
            return "This server can't be taken away"
        if what == "a exited":
            return "done" if browsers["a"].poll() is not None else None
        if what == "pending visit and tab":
            database, = (root / "device-a" / "Tangent Sync").glob("*.sqlite")
            with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
                kinds = {kind for kind, in db.execute("SELECT kind FROM items WHERE waiting")}
            return "done" if {"visit", "tabs"} <= kinds else None
        if what.startswith("uploaded "):
            database, = (root / "device-a" / "Tangent Sync").glob("*.sqlite")
            with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
                sent, = db.execute("SELECT count(*) FROM items WHERE kind = 'password' "
                                   "AND time > 0 AND NOT waiting AND NOT gone").fetchone()
            return "done" if sent == int(what.split()[1]) else None
        if what == "watch":
            if self.hook("watch-uploads") is not True:
                raise RuntimeError("The test server cannot observe uploads")
            return "done"
        if what == "cookie uploads":
            return str(sum(post["accepted"] for post in self.uploads(root, "cookie")))
        if what == "quiet":
            return "sent passwords" if self.uploads(root) else "quiet"
        if what.startswith("sent "):
            # What this device sent since "watch", by kind. IDs are opaque to the server.
            device = what.split()[1]
            kinds = {}
            for folder in ("device-a", "device-b"):
                database, = (root / folder / "Tangent Sync").glob("*.sqlite")
                with closing(sqlite3.connect(database.as_uri() + "?mode=ro", uri=True)) as db:
                    for record, kind in db.execute("SELECT id, kind FROM items"):
                        kinds[base64.urlsafe_b64encode(record).decode().rstrip("=")] = kind
            sent = [kinds.get(id, "unknown") for post in self.hook("upload-attempts")
                    if post["device"] == device for id in post["ids"]]
            return ", ".join(f"{sent.count(k)} {k}" for k in sorted(set(sent))) or "nothing"
        if what.startswith("silent "):
            device = what.split()[1]
            return ("sent records" if any(p["device"] == device
                                         for p in self.hook("upload-attempts")) else "quiet")
        if what == "hold a":
            # Keep the older edit unsent until B's later one is on the server.
            browsers["a"].send_signal(signal.SIGSTOP)
            return "held"
        if what.startswith("release after "):
            posts = self.uploads(root)
            if not any(p["accepted"] and p["device"] == what.split()[2] for p in posts):
                return None
            browsers["a"].send_signal(signal.SIGCONT)
            return "done" if all(p["device"] == what.split()[2] for p in posts) else "A sent first"
        # Every connection ends and new ones are refused, until it's back with
        # what it kept.
        if what == "gone":
            self.stop()
            return "done"
        if what == "back":
            self.start()
            return "done"
        # Nothing answers, as on a train: connections stay open and hang.
        group = os.getpgid(self.process.pid)
        os.killpg(group, {"offline": signal.SIGSTOP, "online": signal.SIGCONT}[what])
        return "done"

    def stop(self):
        if self.process:
            group = os.getpgid(self.process.pid)
            os.killpg(group, signal.SIGCONT)
            os.killpg(group, signal.SIGTERM)
            self.process.wait()
            self.process = None


def answer_questions(root, server, browsers):
    for path in root.glob("ask.*.[ab]"):
        done = root / f"{path.name}.answer"
        if not done.exists():
            answer = server.answer(path.read_text(), root, browsers)
            if answer is not None:
                part = root / f"{path.name}.writing"
                part.write_text(answer)
                part.rename(done)


def run(name, roles, request, root, args, server, display):
    short = name.startswith(("Password", "Forms", "Addresses", "History", "Settings", "Payment", "Service", "Cookie", "NamedSplit", "DeviceList", "Archived", "BookmarkMove"))
    policy = name.startswith(("Settings", "Payment", "ServiceReplacement"))
    fixture = "TangentSyncPolicyTest" if policy else "TangentSyncDevicesTest"
    for old in root.glob("*.[ab]*"):
        old.unlink()  # what they told each other in the last round
    browsers = {}

    def follow(role, process):
        with (root / f"{name}-{role}.log").open("w") as log:
            for line in process.stdout:
                log.write(line)
                log.flush()
                if line.startswith("SYNC "):
                    print(f"{time.monotonic() - start:6.1f} {line[5:]}", end="", flush=True)

    start = time.monotonic()
    threads = []
    try:
        for role in roles.lower():
            directory = root / f"device-{role}"
            directory.mkdir(exist_ok=True)
            browsers[role] = subprocess.Popen(
                [args.binary, "--single-process-tests", f"--user-data-dir={directory}",
                 f"--tangent-dylib={args.library}", "--tangent-sync-lab",
                 *(["--enable-features=AutofillLabelSensitiveAutocomplete"]
                   if name in ("Forms", "Addresses") else []),
                 f"--tangent-sync-test-dir={root}", f"--tangent-sync-role={role}",
                 f"--tangent-sync-email={server.email}", "--gtest_also_run_disabled_tests",
                 f"--gtest_filter={fixture}.DISABLED_{name}",
                 "--ui-test-action-timeout=60000", "--ui-test-action-max-timeout=120000",
                 "--test-launcher-timeout=3600000"],
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace",
                env=dict(os.environ, TANGENT_TEST_DISPLAY="offscreen",
                         SECANT_OFFSCREEN_DISPLAY=display,
                         # What isn't urgent waits 5 minutes in a release.
                         TANGENT_SYNC_SOON_MS="15000" if name == "CookieRate" else "2000",
                         TANGENT_PROFILE_DIR=str(directory)),
            )
            threads.append(threading.Thread(target=follow, args=(role, browsers[role])))
            threads[-1].start()
        while any(b.poll() is None for b in browsers.values()):
            if time.monotonic() - start > (240 if short else 45 * 60):
                raise RuntimeError(f"{name} takes too long")
            if any(b.poll() for b in browsers.values()):
                if not short:
                    time.sleep(5)  # the other one may have something to say about it
                break
            answer_questions(root, server, browsers)
            time.sleep(0.05 if short else 0.2)
    finally:
        for browser in browsers.values():
            if browser.poll() is None:
                browser.kill()
                browser.wait()
        for thread in threads:
            thread.join()
    good = True
    for role, browser in browsers.items():
        log = (root / f"{name}-{role}.log").read_text()
        left = root / f"device-{role}/Tangent Removal"
        if name.endswith("Quit") and role == "a":
            right = (": Failure\n" not in log and (root / "quitting.a").is_file()
                     and "[  PASSED  ]" not in log and not left.exists())
        elif role.upper() in roles:
            right = (": Failure\n" not in log and "[  PASSED  ]" not in log
                     and left.exists() and left.read_text() == request)
        else:
            right = "[  PASSED  ] 1 test." in log and not left.exists()
        if browser.returncode or not right:
            good = False
            print(f"\n{name} failed on {role} ({browser.returncode}):")
            failures = re.findall(r"(?ms)^\S+: Failure\n.*?(?=^Stack trace|^\S+: Failure|^\[|\Z)", log)
            print("\n".join(failures)[:20000] or log[-6000:])
    return good


def empty_file(root, marker, filename):
    # The browser told us its actual regular profile. Both processes have exited.
    device = root / "device-a"
    profile = device / (root / marker).read_text()
    path = profile / filename
    if profile.resolve().parent != device or path.is_symlink() or not path.stat().st_size:
        raise RuntimeError("Expected a populated store in the temporary device")
    for suffix in ("-wal", "-shm", "-journal"):
        path.with_name(path.name + suffix).unlink(missing_ok=True)
    path.unlink()
    path.touch()


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("library", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--keep", type=Path, help="keep both browsers' data and logs here")
    parser.add_argument("--only", choices=PARTS, help="run one part")
    parser.add_argument("--legacy-binary", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--legacy-library", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--update-folder", type=Path,
                        help="two devices across an update: the first run fills this folder, "
                             "each later one, with any build, starts them again from it")
    args = parser.parse_args()
    if args.legacy_binary or args.legacy_library:
        if args.only != "history" or not (args.legacy_binary and args.legacy_library):
            parser.error("The upgrade test needs --only history and both legacy paths")
        PARTS["history"] += (("HistorySeed", "ab", None), ("HistoryUpgrade", "ab", None))
    if args.only in ("passwords", "forms", "addresses", "history", "settings", "payments", "services", "cookies", "tabs", "devices", "archived", "bookmarks") and "SYNC_SERVER" in os.environ:
        parser.error(f"--only {args.only} needs the local test server")
    # An ordinary build opens the account sheet too, but without an account to join.
    if "SYNC_SERVER" not in os.environ and LOCAL.encode() not in args.library.read_bytes():
        parser.error(f"{args.library} can't reach the local server. Build it with "
                     f"TANGENT_LOCAL_LAB=1 TANGENT_SYNC_ORIGIN={LOCAL}")
    display = subprocess.check_output(
        [sys.executable, "-B", ROOT / "scripts/lib/offscreen_display.py", args.binary], text=True,
    ).strip()
    if not display:
        raise RuntimeError("No offscreen display")
    if args.update_folder:
        folder = args.update_folder.resolve()
        name = "UpgradeReturn" if (folder / "device-a").exists() else "UpgradeSeed"
        folder.mkdir(parents=True, exist_ok=True)
        if "SYNC_SERVER" in os.environ:
            parser.error("--update-folder needs the local test server")
        server = Server(keep=folder / "server")
        try:
            return 0 if run(name, "ab", None, folder, args, server, display) else 1
        finally:
            server.stop()
    if args.keep:
        args.keep.mkdir(parents=True)
    root = (args.keep or Path(tempfile.mkdtemp(prefix="tangent-sync-"))).resolve()
    awake = subprocess.Popen(["caffeinate", "-di", "-w", str(os.getpid())])
    server = Server(keep=root / "server")
    try:
        passed = True
        for part in [args.only] if args.only else PARTS:
            kind = {"passwords":"password", "forms":"form", "addresses":"address", "history":"visit",
                    "settings":"setting", "payments":"card", "services":"word", "bookmarks":"item", "cookies":"cookie",
                    "archived":"archived"}.get(part)
            if kind and not server.process:
                print("Skipping local store checks for a deployed server.")
                continue
            for index, (name, roles, request) in enumerate(PARTS[part]):
                restart = name.endswith(("Return", "Restart", "Empty", "Upgrade"))
                if index == 0 or (kind and not restart):
                    folder = root / (name if kind else part)
                    folder.mkdir()
                    server.new_account()
                    ready = True
                if not ready:
                    print(f"== {name} skipped after failed prerequisite", flush=True)
                    continue
                if name == "PasswordEmpty":
                    empty_file(folder, "login-profile", "Login Data")
                elif name.endswith("Empty"):
                    empty_file(folder, "web-profile", "Web Data")
                if name.endswith(("Restart", "Empty")):
                    server.hook("watch-uploads")
                print(f"== {name}", flush=True)
                runtime = args
                if name == "HistorySeed":
                    runtime = argparse.Namespace(binary=args.legacy_binary, library=args.legacy_library)
                ready = run(name, roles, request, folder, runtime, server, display)
                if kind:
                    server.answer("online", folder, {})
                    if ready and name.endswith(("Quit", "Restart", "Empty")):
                        if server.uploads(folder, kind):
                            print(f"{name} unexpectedly uploaded {kind}")
                            ready = False
                if not ready:
                    if not kind:
                        return 1
                    passed = False
        if not passed:
            return 1
        print("All rounds passed.")
        return 0
    finally:
        server.stop()
        awake.terminate()
        if not args.keep:
            shutil.rmtree(root, ignore_errors=True)


if __name__ == "__main__":
    sys.exit(main())
