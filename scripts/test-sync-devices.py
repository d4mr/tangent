#!/usr/bin/env python3
"""Two real browsers that share an account, as people use it.

    scripts/test-sync-devices.py <tangent_browser_tests> <UI library of a lab build>

Starts a server on this computer. With SYNC_SERVER, SYNC_HOOKS, SYNC_HOOKS_KEY
and SYNC_EMAILS it uses the one that's deployed there, like the tests in
sync/server. The library must be built for the same server. See
tangent-chromium/browser/test/tangent_sync_devices_browsertest.mm.
"""

import argparse
import json
import os
from pathlib import Path
import re
import secrets
import shutil
import signal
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
    "sync": (("First", "ab", None), ("Again", "ab", None), ("Reset", "ab", None)),
    "removal": (("Remove", "Ab", "signed out\n"), ("New", "Ab", "confirmed\n"),
                ("Resume", "A", "signed out\n"), ("Clean", "Ab", "signed out\n")),
}


class Server:
    """The one on this computer, or the one at SYNC_SERVER."""

    def __init__(self):
        self.process = None
        self.url = os.environ.get("SYNC_SERVER", LOCAL).rstrip("/")
        self.hooks = os.environ.get("SYNC_HOOKS", f"{self.url}/test")
        self.key = os.environ.get("SYNC_HOOKS_KEY", "")
        self.new_account()
        if "SYNC_SERVER" not in os.environ:
            self.process = subprocess.Popen(
                ["node", "test/local.ts"], cwd=ROOT / "sync/server", text=True,
                env=dict(os.environ, PORT="53613"), stdout=subprocess.PIPE,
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

    def answer(self, what):
        """None: not yet."""
        if what == "code":
            codes = self.codes()
            if len(codes) <= self.used:
                return None
            self.used = len(codes)
            return codes[-1]
        if not self.process:
            return "This server can't be taken away"
        # Nothing answers, as on a train: connections stay open and hang.
        group = os.getpgid(self.process.pid)
        os.killpg(group, {"offline": signal.SIGSTOP, "online": signal.SIGCONT}[what])
        return "done"

    def stop(self):
        if self.process:
            group = os.getpgid(self.process.pid)
            os.killpg(group, signal.SIGCONT)
            os.killpg(group, signal.SIGTERM)


def answer_questions(root, server):
    for path in root.glob("ask.*.[ab]"):
        done = root / f"{path.name}.answer"
        if not done.exists():
            answer = server.answer(path.read_text())
            if answer is not None:
                part = root / f"{path.name}.writing"
                part.write_text(answer)
                part.rename(done)


def run(name, roles, request, root, args, server, display):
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
                 f"--tangent-sync-test-dir={root}", f"--tangent-sync-role={role}",
                 f"--tangent-sync-email={server.email}", "--gtest_also_run_disabled_tests",
                 f"--gtest_filter=TangentSyncDevicesTest.DISABLED_{name}",
                 "--ui-test-action-timeout=60000", "--ui-test-action-max-timeout=120000",
                 "--test-launcher-timeout=3600000"],
                stdout=subprocess.PIPE, stderr=subprocess.STDOUT, text=True, errors="replace",
                env=dict(os.environ, TANGENT_TEST_DISPLAY="offscreen",
                         SECANT_OFFSCREEN_DISPLAY=display,
                         TANGENT_PROFILE_DIR=str(directory)),
            )
            threads.append(threading.Thread(target=follow, args=(role, browsers[role])))
            threads[-1].start()
        while any(b.poll() is None for b in browsers.values()):
            if time.monotonic() - start > 45 * 60:
                raise RuntimeError(f"{name} takes too long")
            if any(b.poll() for b in browsers.values()):
                time.sleep(5)  # the other one may have something to say about it
                break
            answer_questions(root, server)
            time.sleep(0.2)
    finally:
        for browser in browsers.values():
            if browser.poll() is None:
                browser.kill()
        for thread in threads:
            thread.join()
    good = True
    for role, browser in browsers.items():
        log = (root / f"{name}-{role}.log").read_text()
        left = root / f"device-{role}/Tangent Removal"
        if role.upper() in roles:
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


def main():
    parser = argparse.ArgumentParser(description=__doc__,
                                     formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("binary", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("library", type=lambda p: Path(p).resolve(strict=True))
    parser.add_argument("--keep", type=Path, help="keep both browsers' data and logs here")
    parser.add_argument("--only", choices=PARTS, help="run one part")
    args = parser.parse_args()
    display = subprocess.check_output(
        [sys.executable, "-B", ROOT / "scripts/lib/offscreen_display.py", args.binary], text=True,
    ).strip()
    if not display:
        raise RuntimeError("No offscreen display")
    if args.keep:
        args.keep.mkdir(parents=True)
    root = (args.keep or Path(tempfile.mkdtemp(prefix="tangent-sync-"))).resolve()
    awake = subprocess.Popen(["caffeinate", "-di", "-w", str(os.getpid())])
    server = Server()
    try:
        for part in [args.only] if args.only else PARTS:
            folder = root / part
            folder.mkdir()
            server.new_account()
            for name, roles, request in PARTS[part]:
                print(f"== {name}", flush=True)
                if not run(name, roles, request, folder, args, server, display):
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
