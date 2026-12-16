#!/usr/bin/env python3
"""Run the native two-device acceptance test with a loopback lab UI build."""

import argparse
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
import time
import urllib.request
from contextlib import ExitStack

ROOT = Path(__file__).resolve().parents[1]
URL = "http://127.0.0.1:53613"
CASE = "TangentWorkspacePresentationTest.DISABLED_SyncPair"


def launch(stack, *args, **kwargs):
    process = stack.enter_context(subprocess.Popen(args, **kwargs))
    stack.callback(process.terminate)
    return process


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("binary", type=Path)
    parser.add_argument("library", type=Path)
    args = parser.parse_args()
    binary = args.binary.resolve(strict=True)
    library = args.library.resolve(strict=True)
    display = subprocess.check_output(
        [sys.executable, "-B", ROOT / "scripts/lib/offscreen_display.py", binary],
        text=True,
    ).strip()
    if not display:
        raise RuntimeError("No offscreen display")
    with tempfile.TemporaryDirectory() as tmp, ExitStack() as stack:
        launch(stack, "caffeinate", "-di", "-w", str(os.getpid()))
        worker = launch(
            stack, "node", "test/local.ts", cwd=ROOT / "sync/server",
            env=dict(os.environ, PORT="53613"), stdout=subprocess.PIPE, text=True,
        )
        if URL not in worker.stdout.readline():
            raise RuntimeError("Failed to start an isolated sync server")
        root = Path(tmp)
        active = {}
        sent = 0
        start = time.monotonic()
        while time.monotonic() - start < 180:
            for role in ("a", "b"):
                if role == "b" and not (root / "a/ready").exists():
                    continue
                directory = root / role
                if role not in active:
                    directory.mkdir()
                    active[role] = launch(
                        stack, binary, f"--tangent-dylib={library}", "--disable-sync",
                        "--tangent-sync-lab", f"--tangent-sync-test-dir={directory}",
                        "--gtest_also_run_disabled_tests", f"--gtest_filter={CASE}",
                        "--test-launcher-timeout=120000", "--test-launcher-jobs=1", "--test-launcher-retry-limit=0",
                        f"--test-launcher-summary-output={directory}/results.json",
                        *(["--tangent-sync-peer"] if role == "b" else []),
                        env=dict(os.environ, TANGENT_TEST_DISPLAY="offscreen",
                                 SECANT_OFFSCREEN_DISPLAY=display,
                                 TANGENT_PROFILE_DIR=str(directory / "profile")),
                    )
                if active[role].poll():
                    raise RuntimeError(f"Browser {role} failed")
                if (directory / "requested").exists() and not (directory / "code").exists():
                    request = urllib.request.Request(
                        URL + "/test/mail", b'{"to":"pair@example.com"}'
                    )
                    with urllib.request.urlopen(request, timeout=5) as response:
                        codes = [code for mail in json.load(response)
                                 for code in re.findall(r"(?m)^([0-9]{6})$", mail["text"])]
                    if len(codes) > sent:
                        sent = len(codes)
                        (directory / "code").write_text(codes[-1])
            if len(active) == 2 and all(p.poll() == 0 for p in active.values()):
                if not (root / "b/done").exists():
                    raise RuntimeError("The test did not complete")
                print(f"Two-browser sync passed in {time.monotonic() - start:.1f}s")
                return
            time.sleep(0.1)
        raise TimeoutError("Timed out waiting for both browsers")


if __name__ == "__main__":
    main()
