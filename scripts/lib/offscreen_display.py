"""Get the shared Secant virtual display for nonactivating macOS tests."""

from __future__ import annotations

import fcntl
import json
import mmap
import os
from pathlib import Path
import subprocess
import sys
import time

from chromium_tree import shared_chromium_dir

LABEL = "place.tangent.test-display"
CACHE = Path.home() / "Library/Caches/secant-vdisplay.json"


def display_source(checkout: Path) -> Path:
    """Use the same Secant sibling as Cargo, even with a remote Chromium cache."""
    sibling = checkout.parent / "secant"
    if (sibling / "tools/vdisplay/build.sh").is_file():
        return sibling
    return shared_chromium_dir(checkout).parent.parent / "secant"


def running_display(state: Path) -> int | None:
    try:
        info = json.loads(state.read_text())
        pid, display = info["pid"], info["display"]
        if type(pid) is not int or pid <= 0 or type(display) is not int or display <= 0:
            return None
        owner = subprocess.run(["/bin/ps", "-p", str(pid), "-o", "comm="],
                               text=True, capture_output=True)
        if owner.returncode == 0 and Path(owner.stdout.strip()).name == "vdisplay":
            return display
    except (FileNotFoundError, ValueError, KeyError, TypeError):
        pass
    return None


def ensure_display(secant: Path, state: Path) -> int:
    # The cache only locates the display. Each browser process checks live
    # CoreGraphics identity, mirroring and geometry before showing windows.
    with state.with_suffix(".lock").open("a") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX)
        display = running_display(state)
        if display:
            return display
        helper = secant / "target/vdisplay"
        source = secant / "tools/vdisplay/vdisplay.m"
        if not helper.exists() or helper.stat().st_mtime < source.stat().st_mtime:
            subprocess.run([secant / "tools/vdisplay/build.sh"], check=True,
                           stdout=sys.stderr)
        # An editor can reap even nohup children when its command finishes.
        # Give launchd the same helper and state file as Secant's ensure.sh.
        state.write_text("")
        subprocess.run(["/bin/launchctl", "submit", "-l", LABEL,
                        "-o", state, "-e", state.with_suffix(".log"),
                        "--", helper, "--hz", "120"], check=True)
        for _ in range(100):
            time.sleep(0.1)
            display = running_display(state)
            if display:
                return display
        raise RuntimeError(f"Secant Offscreen unavailable. See {state.with_suffix('.log')}")


def require_guard(binary: Path) -> None:
    # An older snapshot would ignore SECANT_OFFSCREEN_DISPLAY entirely.
    with binary.open("rb") as f, mmap.mmap(f.fileno(), 0, access=mmap.ACCESS_READ) as image:
        if image.find(b"BrowserWindowsRespectDisplayMode") < 0:
            raise RuntimeError("Rebuild tangent_browser_tests with the offscreen window guard")


if __name__ == "__main__":
    try:
        if len(sys.argv) > 1:
            require_guard(Path(sys.argv[1]))
        root = Path(__file__).resolve().parents[2]
        secant = display_source(root)
        print(ensure_display(secant, CACHE))
    except (OSError, RuntimeError, ValueError, subprocess.CalledProcessError) as error:
        sys.exit(f"Refusing to run on the desktop. {error}")
