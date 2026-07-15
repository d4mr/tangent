#!/usr/bin/env python3
"""Event fuzzer for Tangent's space/profile/tab state machine.

Drives a REAL running Tangent instance through the --tangent-test-input
harness (file-polling; no UI automation): randomized, seeded sequences of
host events (space select/create/profile-change, tab close/select/pin,
navigations, swipe scroll bursts, Cmd+W) aimed at real ids read back via the
harness's `dump` op. Fails on: process death, any new Chromium crash report,
or invariant violations (visible-window growth).

Usage:
  TANGENT_TEST_INPUT=1 scripts/run-tangent.sh &   # app must be frontmost
  python3 scripts/fuzz-tangent.py --seed 1234 --minutes 10

Every failure prints the seed and the last batches — a seed replays the run.
Pass criteria and the behavioral contract live in
docs/cross-profile-spaces.md ("Testing").
"""

import argparse
import glob
import json
import os
import random
import subprocess
import sys
import time

INPUT_PATH = "/tmp/tangent-test-input.txt"
STATE_PATH = "/tmp/tangent-test-state.json"
CRASH_GLOB = os.path.expanduser(
    "~/Library/Logs/DiagnosticReports/Chromium-*.ips"
)


def write_batch(lines):
    """Write one command batch and wait for the harness to consume it."""
    with open(INPUT_PATH, "w") as f:
        f.write("\n".join(lines) + "\n")
    deadline = time.time() + 5.0
    while time.time() < deadline:
        try:
            if os.path.getsize(INPUT_PATH) == 0:
                return True
        except OSError:
            return True
        time.sleep(0.05)
    return False  # never consumed — app gone or not frontmost


def read_state():
    try:
        os.remove(STATE_PATH)
    except FileNotFoundError:
        pass
    if not write_batch(["dump"]):
        return None
    deadline = time.time() + 5.0
    while time.time() < deadline:
        try:
            with open(STATE_PATH) as f:
                return json.load(f)
        except (FileNotFoundError, json.JSONDecodeError):
            time.sleep(0.05)
    return None


def chromium_pid():
    out = subprocess.run(
        ["pgrep", "-f", "out/Tangent/Chromium.app/Contents/MacOS/Chromium"],
        capture_output=True,
        text=True,
    ).stdout.split()
    return int(out[0]) if out else None


def ev(obj):
    return "event " + json.dumps(obj, separators=(",", ":"))


class Fuzzer:
    def __init__(self, rng, state):
        self.rng = rng
        self.baseline_visible = state["visible_browser_count"]

    def batch(self, state):
        """Generate one randomized action batch against current state."""
        rng = self.rng
        spaces = state.get("spaces", [])
        actions = []
        n = rng.randint(1, 6)
        for _ in range(n):
            roll = rng.random()
            if roll < 0.22 and spaces:
                space = rng.choice(spaces)
                actions.append(ev({"type": "space_selected",
                                   "space_id": space["id"]}))
            elif roll < 0.34:
                # Navigate in a new tab (grows the active space's partition).
                actions.append(ev({"type": "navigate", "target": "new_tab",
                                   "input": "about:blank"}))
            elif roll < 0.46:
                tabs = [t for s in spaces for t in s["tabs"]]
                if tabs:
                    actions.append(ev({"type": "tab_selected",
                                       "tab_id": rng.choice(tabs)}))
            elif roll < 0.56:
                tabs = [t for s in spaces for t in s["tabs"]]
                if tabs:
                    actions.append(ev({"type": "tab_closed",
                                       "tab_id": rng.choice(tabs)}))
            elif roll < 0.62:
                actions.append(ev({"type": "space_create_requested"}))
            elif roll < 0.70 and spaces:
                # Cross-profile switch pressure: prefer selecting a space
                # whose profile differs from the active space's (exercises
                # EnsureHiddenBrowser / transplant / keep-alive paths).
                # NOTE: there is NO space_profile_changed host event —
                # profile re-binding only flows through the native space
                # menu; when a Tangent-native profile flow lands, add its
                # event here.
                active = next((s for s in spaces
                               if s["id"] == state.get("active_space")), None)
                foreign = [s for s in spaces
                           if active and s["profile_key"] != active["profile_key"]]
                target = rng.choice(foreign or spaces)
                actions.append(ev({"type": "space_selected",
                                   "space_id": target["id"]}))
            elif roll < 0.80:
                # Swipe burst: a horizontal wheel stream over the sidebar,
                # then silence (the wheel heuristic commits or springs back).
                x, y = 100, 400
                dx = rng.choice([-1, 1]) * rng.randint(20, 60)
                for _ in range(rng.randint(3, 12)):
                    actions.append(f"scroll {x} {y} {dx} 0")
            elif roll < 0.88:
                actions.append("key cmd+w")
            elif roll < 0.94:
                actions.append("key cmd+t")
                for c in rng.choice(["ab", "xyz", "q"]):
                    actions.append(f"key {c}")
                actions.append(
                    "key enter" if rng.random() < 0.5 else "key escape")
            else:
                tabs = [t for s in spaces for t in s["tabs"]]
                if tabs:
                    actions.append(ev({"type": "tab_pin_toggled",
                                       "tab_id": rng.choice(tabs)}))
        return actions

    def check_invariants(self, state):
        problems = []
        if state["visible_browser_count"] > self.baseline_visible:
            problems.append(
                f"visible windows grew: {state['visible_browser_count']} > "
                f"baseline {self.baseline_visible}")
        return problems


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--seed", type=int,
                        default=random.randrange(1 << 32))
    parser.add_argument("--minutes", type=float, default=5.0)
    args = parser.parse_args()

    pid = chromium_pid()
    if not pid:
        sys.exit("Tangent is not running (launch with TANGENT_TEST_INPUT=1).")
    state = read_state()
    if state is None:
        sys.exit("Harness not responding — is the window frontmost and "
                 "--tangent-test-input active?")
    if state["visible_browser_count"] != 1:
        sys.exit(f"FAIL AT LAUNCH: {state['visible_browser_count']} visible "
                 "windows before any fuzzing (startup must "
                 "open exactly one).")

    baseline_crashes = set(glob.glob(CRASH_GLOB))
    rng = random.Random(args.seed)
    fuzzer = Fuzzer(rng, state)
    history = []
    deadline = time.time() + args.minutes * 60
    batches = 0

    print(f"fuzz seed={args.seed} minutes={args.minutes} pid={pid} "
          f"baseline_visible={fuzzer.baseline_visible}")

    def fail(reason):
        print(f"\nFAIL: {reason}")
        print(f"seed: {args.seed}  batches: {batches}")
        print("last batches:")
        for b in history[-10:]:
            for line in b:
                print(f"  {line}")
        sys.exit(1)

    while time.time() < deadline:
        batch = fuzzer.batch(state)
        if not batch:
            continue
        history.append(batch)
        batches += 1
        if not write_batch(batch):
            if chromium_pid() is None:
                fail("process died mid-batch")
            # A wedge here usually means something took key-window status.
            # Re-activate BY PID and grab one diagnostic dump before failing
            # so the report shows what appeared. NEVER `tell application ...
            # to activate`: that LAUNCHES a second bare instance if the app
            # isn't registered yet.
            subprocess.run(["osascript", "-e",
                            'tell application "System Events" to set '
                            f"frontmost of (first process whose unix id is "
                            f"{chromium_pid()}) to true"], capture_output=True)
            recovered = read_state()
            detail = (f" — post-activate state: visible="
                      f"{recovered['visible_browser_count']}, browsers="
                      f"{recovered['browser_count']}" if recovered else
                      " — state unrecoverable even after activate")
            fail("harness stopped consuming (focus stolen? window "
                 f"closed?){detail}")
        time.sleep(0.15)

        new_crashes = set(glob.glob(CRASH_GLOB)) - baseline_crashes
        if new_crashes:
            fail(f"new crash report(s): {sorted(new_crashes)}")
        if chromium_pid() is None:
            fail("process died")

        state = read_state()
        if state is None:
            if chromium_pid() is None:
                fail("process died (dump never answered)")
            fail("dump timed out — likely hang (HangWatcher?)")
        problems = fuzzer.check_invariants(state)
        if problems:
            fail("; ".join(problems))
        if batches % 25 == 0:
            print(f"  {batches} batches, "
                  f"{sum(len(s['tabs']) for s in state['spaces'])} tabs, "
                  f"{len(state['spaces'])} spaces, "
                  f"visible={state['visible_browser_count']}")

    print(f"\nPASS: {batches} batches, seed {args.seed}, no crashes, "
          f"invariants held.")


if __name__ == "__main__":
    main()
