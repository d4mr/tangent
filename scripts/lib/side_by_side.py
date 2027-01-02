#!/usr/bin/env python3
"""Run independent checks a few at a time. Every one runs, and any failure counts.

Reads one shell command a line. Each check's output comes in one piece when it
ends, with the seconds it took. TANGENT_CHECK_JOBS sets how many run at once;
the default of 4 leaves the machine to the person using it.
"""

from concurrent.futures import ThreadPoolExecutor, as_completed
import os
import subprocess
import sys
import time


def run(command):
    start = time.monotonic()
    done = subprocess.run(["/bin/bash", "-c", command], stdin=subprocess.DEVNULL,
                          stdout=subprocess.PIPE, stderr=subprocess.STDOUT)
    return command, done.returncode, time.monotonic() - start, done.stdout


def main():
    commands = [line.strip() for line in sys.stdin if line.strip()]
    jobs = int(os.environ.get("TANGENT_CHECK_JOBS", "4"))
    if not commands or jobs < 1:
        sys.exit("side_by_side.py: no checks to run, or TANGENT_CHECK_JOBS below 1")
    failed = []
    with ThreadPoolExecutor(jobs) as pool:
        for each in as_completed([pool.submit(run, command) for command in commands]):
            command, code, seconds, output = each.result()
            print(f"== {command} ({seconds:.1f}s)", flush=True)
            sys.stdout.buffer.write(output)
            sys.stdout.flush()
            if code:
                failed.append(f"{command} (exit {code})")
    if failed:
        sys.exit("FAILED:\n  " + "\n  ".join(failed))
    print(f"{len(commands)} checks passed.")


if __name__ == "__main__":
    main()
