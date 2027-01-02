#!/usr/bin/env python3
"""Run a heavy command once enough of this Mac's cores are free.

    scripts/share-cores.py nice cargo test          takes 4 cores
    scripts/share-cores.py -n 2 nice cargo clippy   takes 2

Several checkouts, people and agents build on one machine. One lock for all of
them leaves most cores idle, and no lock starts everything at once. This hands
out cores: every command started through here, in any checkout, shares all but
two of them, and waits its turn when they are taken.

The command is told its share through CARGO_BUILD_JOBS, RUST_TEST_THREADS and
JOBS (sync/check.sh), unless the caller set those. A command started by one that already has cores uses those.
TANGENT_SHARED_CORES changes how many cores are shared.
"""
import argparse
import fcntl
import os
from pathlib import Path
import signal
import subprocess
import sys
import time

HELD = "TANGENT_CORES"


def take(folder: Path, total: int, wanted: int) -> list[int]:
    """Lock `wanted` of the `total` core files. The kernel frees a lock when its
    process ends, however it ends, so a crash can't leave a core taken."""
    folder.mkdir(mode=0o777, exist_ok=True)
    door = os.open(folder / "door", os.O_CREAT | os.O_RDWR, 0o666)
    cores = [os.open(folder / str(n), os.O_CREAT | os.O_RDWR, 0o666) for n in range(total)]
    mine: list[int] = []

    def collect() -> bool:
        for core in cores:
            if len(mine) < wanted and core not in mine and locked(core):
                mine.append(core)
        return len(mine) == wanted

    # Only the one at the door collects cores. Two collecting at once could
    # each hold half of what they need and wait for ever.
    if not locked(door) or not collect():
        print(f"Waiting for {wanted} of {total} shared cores", file=sys.stderr, flush=True)
        fcntl.flock(door, fcntl.LOCK_EX)
        while not collect():
            time.sleep(0.1)
    os.close(door)
    for core in cores:
        if core not in mine:
            os.close(core)
    return mine


def locked(file: int) -> bool:
    try:
        fcntl.flock(file, fcntl.LOCK_EX | fcntl.LOCK_NB)
        return True
    except BlockingIOError:
        return False


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("-n", type=int, default=4, metavar="CORES")
    parser.add_argument("command", nargs=argparse.REMAINDER)
    args = parser.parse_args()
    if not args.command or args.n < 1:
        parser.error("name a command, and at least one core")
    if HELD in os.environ:
        os.execvp(args.command[0], args.command)

    total = int(os.environ.get("TANGENT_SHARED_CORES") or max(1, (os.cpu_count() or 4) - 2))
    wanted = min(args.n, total)
    held = take(Path(os.environ.get("TANGENT_CORES_DIR", "/tmp/tangent-cores")), total, wanted)

    env = {"CARGO_BUILD_JOBS": str(wanted), "RUST_TEST_THREADS": str(wanted), "JOBS": str(min(wanted, 8)),
           **os.environ, HELD: str(wanted)}
    # The locks stay in this process. A build can leave a compiler daemon
    # behind, which must not keep the cores.
    child = subprocess.Popen(args.command, env=env)
    for name in (signal.SIGINT, signal.SIGTERM, signal.SIGHUP):
        signal.signal(name, lambda number, _: child.send_signal(number))
    status = child.wait()
    for core in held:
        os.close(core)
    return status if status >= 0 else 128 - status


if __name__ == "__main__":
    sys.exit(main())
