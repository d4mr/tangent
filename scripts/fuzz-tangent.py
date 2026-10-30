#!/usr/bin/env python3
"""Event fuzzer for Tangent's space/profile/tab state machine.

Drives a REAL running Tangent instance through the --tangent-test-input
harness (file-polling; no UI automation): randomized, seeded sequences of
host events (space select/create/profile-change, tab close/select/pin,
favorite toggle, split create/dissolve, navigations, swipe scroll bursts,
Cmd+W) aimed at real ids read back via the harness's `dump` op. Fails on:
process death, any new Tangent crash report, or invariant violations
(visible-window growth, saved-row folder/instance-host disagreement, or split
panes not claimed by one viewport).

With --gestures a Tier C layer joins the mix: REAL input posted at the
on-screen window via pyobjc/Quartz CGEvents — phase-encoded trackpad-like
scroll streams (began/changed/ended plus momentum, and adversarial
fragments: bare maybegin finger-rests, momentum-only tails), titlebar
press-drag-release window drags, and palette-overlay interleaves (opened
through browser_command, closed with the harness's escape op). Its oracles read the RUST_LOG=debug
"drag zones gate ->" / "drag zones push" lines from /tmp/chromium.log:
a gate-open drag must move the window, a gate-closed drag must NOT, and
the zones gate must recover to open within 2.5s of every stream ending.
Tier C needs `pip3 install pyobjc-framework-Quartz`, the app frontmost,
and Accessibility permission for the posting terminal (System Settings >
Privacy & Security > Accessibility) — without it CGEventPost is silently
dropped; the fuzzer detects that and aborts instead of reporting false
drag failures.

Usage:
  TANGENT_TEST_INPUT=1 scripts/run-tangent.sh &   # app must be frontmost
  python3 scripts/fuzz-tangent.py --seed 1234 --minutes 10 [--gestures]

Every failure prints the seed, the last batches, and (with --gestures) the
last gesture ops with coordinates/phases — a seed replays the run.
The invariants are those of docs/tab-model.md, "Executable model and tests".
"""

import argparse
import glob
import json
import math
import os
import random
import re
import subprocess
import sys
import time

INPUT_PATH = "/tmp/tangent-test-input.txt"
STATE_PATH = "/tmp/tangent-test-state.json"
LOG_PATH = "/tmp/chromium.log"
CRASH_GLOB = os.path.expanduser(
    "~/Library/Logs/DiagnosticReports/Tangent-*.ips"
)
# The dev bundle's executable, as scripts/run-tangent.sh matches it.
APP_PATTERN = r"/out/[^/]+/Tangent\.app/Contents/MacOS/Tangent( |$)"
APP_NAME = "Tangent"
# The palette opens on IDC_NEW_TAB (chrome_command_ids.h), the command a real
# Cmd+T runs. The harness `key` op goes straight to GPUI and never reaches
# Chromium's accelerators, so `key cmd+t` opens nothing.
PALETTE_OPEN = 'event {"type":"browser_command","command":34014}'

# The two RUST_LOG=debug lines the drag oracles key off (frame.rs /
# drag_regions.rs). A "push" carries count+enabled; a bare "gate ->" flip
# carries only the boolean.
GATE_RE = re.compile(r"drag zones gate -> (true|false)")
PALETTE_GATE_RE = re.compile(r"drag zones gate -> false:.* palette=true ")
PUSH_RE = re.compile(r"drag zones push: count=(\d+) enabled=(true|false)")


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
        ["pgrep", "-f", APP_PATTERN],
        capture_output=True,
        text=True,
    ).stdout.split()
    return int(out[0]) if out else None


def ev(obj):
    return "event " + json.dumps(obj, separators=(",", ":"))


def import_quartz():
    """Late import so plain (non---gestures) runs never need pyobjc."""
    try:
        import Quartz
        return Quartz
    except ImportError:
        sys.exit("--gestures needs the Quartz bindings: "
                 "pip3 install pyobjc-framework-Quartz")


def tangent_window_frame(Q):
    """(x, y, w, h) of the largest on-screen Tangent window, or None.

    Global CG coordinates (origin top-left of the main display) — the same
    space CGEventPost expects, so points derived from this frame need no
    conversion.
    """
    infos = Q.CGWindowListCopyWindowInfo(
        Q.kCGWindowListOptionOnScreenOnly
        | Q.kCGWindowListExcludeDesktopElements,
        Q.kCGNullWindowID) or []
    best = None
    for info in infos:
        if info.get("kCGWindowOwnerName") != APP_NAME:
            continue
        if info.get("kCGWindowLayer", 0) != 0:
            continue  # status items / popups live on nonzero layers
        b = info.get("kCGWindowBounds") or {}
        frame = (float(b.get("X", 0)), float(b.get("Y", 0)),
                 float(b.get("Width", 0)), float(b.get("Height", 0)))
        if frame[2] < 200 or frame[3] < 200:
            continue  # tooltips masquerade as tiny layer-0 windows
        if best is None or frame[2] * frame[3] > best[2] * best[3]:
            best = frame
    return best


def log_size():
    try:
        return os.path.getsize(LOG_PATH)
    except OSError:
        return 0


def log_since(offset):
    """The app log's lines written after byte `offset`."""
    try:
        with open(LOG_PATH, "rb") as f:
            f.seek(offset)
            return f.read().decode("utf-8", "replace").splitlines()
    except OSError:
        return []


def log_tail(n):
    """Last n lines of the app's stderr log (RUST_LOG=debug in fuzz runs)."""
    try:
        with open(LOG_PATH, "rb") as f:
            f.seek(0, os.SEEK_END)
            f.seek(max(0, f.tell() - 65536))
            data = f.read().decode("utf-8", "replace")
    except OSError:
        return []
    return data.splitlines()[-n:]


def last_drag_gate():
    """(gate_open, raw_line) from the newest gate/push log line, else None.

    A push line wins if newer (open = enabled AND count>0); a gate flip line
    carries only the boolean. None = no line anywhere in the tail, i.e. the
    app is not logging at debug level.
    """
    for line in reversed(log_tail(400)):
        m = PUSH_RE.search(line)
        if m:
            return (m.group(2) == "true" and int(m.group(1)) > 0, line)
        m = GATE_RE.search(line)
        if m:
            return (m.group(1) == "true", line)
    return None


def palette_gate_closed(lines):
    """Whether `lines` hold the gate flip the palette opening causes."""
    return any(PALETTE_GATE_RE.search(line) for line in lines)


class Fuzzer:
    def __init__(self, rng, state):
        self.rng = rng
        self.baseline_visible = state["visible_browser_count"]
        self.pending_oracle = None
        self.semantic_counts = {
            "favorite-toggle": 0,
            "split-create": 0,
            "split-dissolve": 0,
        }

    def batch(self, state):
        """Generate one randomized action batch against current state."""
        rng = self.rng
        spaces = state.get("spaces", [])
        self.pending_oracle = None

        # Authority probes are single-op batches. Keeping them alone
        # means the immediately following dump observes THEIR postcondition;
        # a later close/select cannot mask a bad intermediate state. Six
        # percent each keeps them woven through ordinary navigation pressure
        # without dominating the UI/input mix.
        semantic_roll = rng.random()
        active_space_id = state.get("active_space")
        active_space = next(
            (space for space in spaces if space["id"] == active_space_id),
            None,
        )
        if semantic_roll < 0.06 and active_space:
            candidates = [
                row for row in active_space.get("saved_tabs", [])
                if not row.get("is_folder", False) and row.get("tab_id")
            ]
            if candidates:
                row = rng.choice(candidates)
                favorite = not row.get("favorite", False)
                self.pending_oracle = {
                    "kind": "favorite-toggle",
                    "space_id": active_space_id,
                    "saved_id": row["saved_id"],
                    "favorite": favorite,
                    "was_loaded": row.get("loaded", False),
                }
                self.semantic_counts["favorite-toggle"] += 1
                return [
                    f"favorite-toggle {row['saved_id']} "
                    f"{1 if favorite else 0}"
                ]

        if semantic_roll < 0.12 and active_space:
            details = active_space.get("tab_details", [])
            active_tab = active_space.get("active_tab")
            active_detail = next(
                (tab for tab in details if tab.get("id") == active_tab), None
            )
            focused_viewport = next(
                (
                    viewport for viewport in state.get("viewports", [])
                    if viewport.get("focused")
                    and viewport.get("committed_space") == active_space_id
                ),
                None,
            )
            if active_detail and active_detail.get("split_id"):
                split_id = active_detail["split_id"]
                panes = [
                    tab["id"] for tab in details
                    if tab.get("split_id") == split_id
                ]
                if len(panes) == 2:
                    self.pending_oracle = {
                        "kind": "split-dissolve",
                        "space_id": active_space_id,
                        "split_id": split_id,
                        "panes": panes,
                    }
                    self.semantic_counts["split-dissolve"] += 1
                    return ["split-dissolve"]
            elif (
                active_detail
                and focused_viewport
                and focused_viewport.get("presentation") == "single"
                and focused_viewport.get("displayed_tabs")
                and focused_viewport["displayed_tabs"][0].get("id")
                == active_tab
                and not focused_viewport["displayed_tabs"][0].get("favorite")
            ):
                candidates = [
                    tab for tab in details
                    if tab.get("id") != active_tab and not tab.get("split_id")
                ]
                if candidates:
                    other = rng.choice(candidates)["id"]
                    self.pending_oracle = {
                        "kind": "split-create",
                        "space_id": active_space_id,
                        "panes": [active_tab, other],
                    }
                    self.semantic_counts["split-create"] += 1
                    return [f"split-create {other}"]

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
                actions.append(PALETTE_OPEN)
                for c in rng.choice(["ab", "xyz", "q"]):
                    actions.append(f"key {c}")
                actions.append(
                    "key enter" if rng.random() < 0.5 else "key escape")
            else:
                tabs = [t for s in spaces for t in s["tabs"]]
                if tabs:
                    actions.append(ev({"type": "tab_favorite_set",
                                       "tab_id": rng.choice(tabs),
                                       "favorite": rng.random() < 0.5}))
        return actions

    def check_invariants(self, state):
        problems = []
        checker = state.get("invariants", {})
        if not checker.get("ok", False):
            errors = checker.get("errors", ["checker verdict missing"])
            problems.append("system invariant checker: " + "; ".join(errors))
        if state["visible_browser_count"] > self.baseline_visible:
            problems.append(
                f"visible windows grew: {state['visible_browser_count']} > "
                f"baseline {self.baseline_visible}")

        # Folder membership is the favorite fact; a materialized row must live
        # in the corresponding authoritative host and never in both hosts.
        for space in state.get("spaces", []):
            for row in space.get("saved_tabs", []):
                if row.get("is_folder", False):
                    continue
                expected_folder = (
                    "favorites" if row.get("favorite", False) else "space"
                )
                if row.get("folder_membership") != expected_folder:
                    problems.append(
                        f"saved {row.get('saved_id')} favorite="
                        f"{row.get('favorite')} but folder="
                        f"{row.get('folder_membership')}"
                    )
                host = row.get("instance_host")
                if host == "conflict":
                    problems.append(
                        f"saved {row.get('saved_id')} has instances in both "
                        "space and favorites hosts"
                    )
                elif row.get("loaded", False) and host != expected_folder:
                    problems.append(
                        f"saved {row.get('saved_id')} folder={expected_folder} "
                        f"but live instance host={host}"
                    )

        # Every projected split is a two-pane claim owned by that one viewport.
        for viewport in state.get("viewports", []):
            if viewport.get("presentation") != "split":
                continue
            panes = viewport.get("displayed_tabs", [])
            if len(panes) != 2:
                problems.append(
                    f"viewport {viewport.get('id')} split has {len(panes)} "
                    "claimed panes"
                )
                continue
            claimants = {pane.get("claimed_viewport") for pane in panes}
            if claimants != {viewport.get("id")}:
                problems.append(
                    f"viewport {viewport.get('id')} split pane claims are "
                    f"{sorted(str(value) for value in claimants)}"
                )

        oracle = self.pending_oracle
        self.pending_oracle = None
        if not oracle:
            return problems

        space = next(
            (
                candidate for candidate in state.get("spaces", [])
                if candidate.get("id") == oracle["space_id"]
            ),
            None,
        )
        if not space:
            problems.append(
                f"{oracle['kind']} target space {oracle['space_id']} vanished"
            )
            return problems

        if oracle["kind"] == "favorite-toggle":
            row = next(
                (
                    candidate for candidate in space.get("saved_tabs", [])
                    if candidate.get("saved_id") == oracle["saved_id"]
                ),
                None,
            )
            if not row:
                problems.append(
                    f"favorite-toggle target {oracle['saved_id']} vanished"
                )
            else:
                expected_host = "favorites" if oracle["favorite"] else "space"
                if row.get("favorite") != oracle["favorite"]:
                    problems.append(
                        f"favorite-toggle {oracle['saved_id']} did not reach "
                        f"favorite={oracle['favorite']}"
                    )
                if oracle["was_loaded"] and (
                    not row.get("loaded")
                    or row.get("instance_host") != expected_host
                ):
                    problems.append(
                        f"favorite-toggle {oracle['saved_id']} lost/misplaced "
                        f"live instance: expected {expected_host}, got "
                        f"{row.get('instance_host')}"
                    )
            return problems

        details = space.get("tab_details", [])
        if oracle["kind"] == "split-dissolve":
            remaining = [
                tab.get("id") for tab in details
                if tab.get("id") in oracle["panes"] and tab.get("split_id")
            ]
            if remaining:
                problems.append(
                    f"split-dissolve {oracle['split_id']} left split panes "
                    f"{remaining}"
                )
            return problems

        expected_panes = set(oracle["panes"])
        matching = []
        for viewport in state.get("viewports", []):
            panes = viewport.get("displayed_tabs", [])
            if (
                viewport.get("presentation") == "split"
                and {pane.get("id") for pane in panes} == expected_panes
            ):
                matching.append(viewport)
        if len(matching) != 1:
            problems.append(
                f"split-create panes {sorted(expected_panes)} projected by "
                f"{len(matching)} viewports"
            )
        else:
            viewport = matching[0]
            if any(
                pane.get("claimed_viewport") != viewport.get("id")
                for pane in viewport.get("displayed_tabs", [])
            ):
                problems.append(
                    f"split-create panes {sorted(expected_panes)} are not both "
                    f"claimed by viewport {viewport.get('id')}"
                )
        return problems


class GestureFuzzer:
    """Tier C: real CGEvents at the on-screen window (--gestures).

    Everything here goes through CGEventPost(kCGHIDEventTap) — the OS-level
    path real trackpads and mice take — so it exercises the full macOS event
    routing the file harness bypasses. Requires Accessibility permission for
    the posting process; a silent-drop is detected (3+ gate-open drags that
    never move the window, with no drag EVER having moved it) and aborts
    with the fix instead of reporting false failures.
    """

    # kCGScrollWheelEventScrollPhase values (CGEventTypes.h).
    PH_MAYBEGIN, PH_BEGAN, PH_CHANGED, PH_ENDED, PH_CANCELLED = 128, 1, 2, 4, 8
    # kCGScrollWheelEventMomentumPhase values.
    MO_NONE, MO_BEGIN, MO_CONTINUE, MO_END = 0, 1, 2, 3

    def __init__(self, Q, rng):
        self.Q = Q
        self.rng = rng
        self.glog = []          # replay trail: recent ops with coords/phases
        self.counts = {}
        self.log_warned = False
        self.moved_once = False  # a drag has moved the window: posts land
        self.gated_still = 0     # gate-open drags that did not move it

    def round(self, frame):
        """One gesture op against the current frame; problem string or None."""
        roll = self.rng.random()
        if roll < 0.30:
            op = "swipe_stream"
            problem = self._op_stream(frame, "swipe")
        elif roll < 0.45:
            op = "vertical_stream"
            problem = self._op_stream(frame, "vertical")
        elif roll < 0.55:
            op = "finger_rest"
            problem = self._op_stream(frame, "finger_rest")
        elif roll < 0.65:
            op = "momentum_only"
            problem = self._op_stream(frame, "momentum_only")
        elif roll < 0.85:
            op = "window_drag"
            problem = self._op_drag(frame)
        else:
            op = "palette_interleave"
            problem = self._op_palette_interleave(frame)
        self.counts[op] = self.counts.get(op, 0) + 1
        return problem

    # -- ops ----------------------------------------------------------------

    def _op_stream(self, frame, variant):
        self._post_stream_body(frame, variant)
        return self._zones_recovery(f"after {variant} stream")

    def _post_stream_body(self, frame, variant):
        """Post one scroll stream. Well-formed swipes are dx-dominant over the
        sidebar third (the space-switch heuristic's home turf); vertical
        control streams live in the content third. Adversarial variants:
        finger_rest = a bare maybegin with no follow-up, momentum_only = a
        momentum fragment with no preceding gesture."""
        rng = self.rng
        x, y = self._pick_point(frame, sidebar=(variant == "swipe"))
        self._note(f"stream variant={variant} at ({x:.0f},{y:.0f})")
        self._post_mouse(self.Q.kCGEventMouseMoved, x, y)
        if variant == "finger_rest":
            self._post_scroll(x, y, 0, 0, self.PH_MAYBEGIN, self.MO_NONE)
            return
        if variant == "momentum_only":
            dx = rng.choice([-1, 1]) * rng.randint(10, 40)
            if rng.random() < 0.6:
                self._post_scroll(x, y, dx, 0, 0, self.MO_BEGIN)
            for _ in range(rng.randint(1, 5)):
                dx = int(dx * 0.7)
                self._post_scroll(x, y, dx, 0, 0, self.MO_CONTINUE)
            if rng.random() < 0.6:  # sometimes drop the end, adversarially
                self._post_scroll(x, y, 0, 0, 0, self.MO_END)
            return
        # Well-formed gesture: optional maybegin, began, N changed with
        # small dominant-axis deltas (sign flips mid-stream keep direction
        # heuristics honest), ended-or-cancelled, optional momentum tail.
        dom = rng.choice([-1, 1])
        if variant == "swipe":
            def delta():
                return (dom * rng.randint(8, 45), rng.randint(-6, 6))
        else:
            def delta():
                return (rng.randint(-6, 6), dom * rng.randint(8, 45))
        if rng.random() < 0.5:
            self._post_scroll(x, y, 0, 0, self.PH_MAYBEGIN, self.MO_NONE)
        self._post_scroll(x, y, 0, 0, self.PH_BEGAN, self.MO_NONE)
        for _ in range(rng.randint(2, 10)):
            dx, dy = delta()
            if rng.random() < 0.15:
                dx, dy = -dx, -dy
            self._post_scroll(x, y, dx, dy, self.PH_CHANGED, self.MO_NONE)
        if rng.random() < 0.10:
            self._post_scroll(x, y, 0, 0, self.PH_CANCELLED, self.MO_NONE)
            return
        self._post_scroll(x, y, 0, 0, self.PH_ENDED, self.MO_NONE)
        if rng.random() < 0.5:
            dx, dy = delta()
            self._post_scroll(x, y, dx, dy, 0, self.MO_BEGIN)
            for _ in range(rng.randint(1, 6)):
                dx, dy = int(dx * 0.7), int(dy * 0.7)
                self._post_scroll(x, y, dx, dy, 0, self.MO_CONTINUE)
            self._post_scroll(x, y, 0, 0, 0, self.MO_END)

    def _op_drag(self, frame):
        """Titlebar press-drag-release, checked against the zones gate.

        Gate open (zones pushed, no overlay): the window MUST move at least
        half the drag distance. Gate closed: the drag landing on GPUI overlay
        chrome MUST NOT move the window — the inverse invariant.
        """
        Q, rng = self.Q, self.rng
        gate = last_drag_gate()
        if gate is None:
            self._warn_no_log()
        x0, y0 = frame[0], frame[1]
        sx = x0 + rng.randint(120, 190)      # titlebar drag-zone band
        sy = y0 + rng.randint(10, 24)
        ex = max(5.0, sx + rng.choice([-1, 1]) * rng.randint(60, 140))
        ey = sy + rng.randint(0, 30)         # never up into the menu bar
        dist = math.hypot(ex - sx, ey - sy)
        self._note(f"drag ({sx:.0f},{sy:.0f})->({ex:.0f},{ey:.0f}) "
                   f"gate={'?' if gate is None else gate[0]}")
        self._post_mouse(Q.kCGEventLeftMouseDown, sx, sy)
        steps = rng.randint(8, 15)
        for i in range(1, steps + 1):
            t = i / steps
            self._post_mouse(Q.kCGEventLeftMouseDragged,
                             sx + (ex - sx) * t, sy + (ey - sy) * t)
        self._post_mouse(Q.kCGEventLeftMouseUp, ex, ey)
        time.sleep(0.35)  # window-server settle before re-reading the frame
        after = tangent_window_frame(Q)
        if after is None:
            return "window vanished from screen after drag"
        moved = math.hypot(after[0] - x0, after[1] - y0)
        if moved >= 1.0:
            self.moved_once = True
        if gate is None:
            return None  # no debug log — no drag oracle this run
        gate_open, gate_line = gate
        if gate_open:
            if moved >= dist / 2:
                return None
            self.gated_still += 1
            if not self.moved_once:
                # Could be a real bug — or CGEventPost dropped for lack of
                # Accessibility. Withhold the verdict until posting is proven
                # by any moving drag; 3 strikes with zero movement ever means
                # the events are not landing at all.
                if self.gated_still >= 3:
                    sys.exit(
                        "\nABORT: 3+ gate-open drags never moved the window "
                        "and no drag EVER moved it — CGEventPost is being "
                        "dropped, not a Tangent bug. Grant Accessibility to "
                        "your terminal in System Settings > Privacy & "
                        "Security > Accessibility and rerun.")
                self._note("no movement; verdict withheld until posting "
                           "proven (Accessibility?)")
                return None
            return ("drag_failure: gate open but window moved only "
                    f"{moved:.0f}px < {dist / 2:.0f}px "
                    f"(frame {frame} -> {after}; gate line: "
                    f"{gate_line.strip()}; log tail:\n    "
                    + "\n    ".join(log_tail(20)))
        if moved >= dist / 2:
            return ("overlay drag moved the window with zones gated off "
                    f"({moved:.0f}px, frame {frame} -> {after}; gate line: "
                    f"{gate_line.strip()})")
        return None

    def _op_palette_interleave(self, frame):
        """Overlay interleave: open the GPUI palette the way Cmd+T does,
        require that it opened (on Landing, that it stayed closed), scroll
        while it is open, optionally drag (the gate should be closed,
        exercising the inverse invariant), escape to close, then require
        zones recovery."""
        problem = self._zones_recovery("before palette interleave")
        if problem:
            return problem
        state = read_state()
        if state is None:
            return "dump timed out before palette interleave"
        offset = log_size()
        if not write_batch([PALETTE_OPEN]):
            return "harness stopped consuming while opening palette"
        if state["empty_state"]:
            # Landing: Cmd+T focuses the page's inline input and the modal
            # palette stays closed, keeping the drag zones (open_palette).
            return self._palette_stayed_closed(offset)
        problem = self._palette_opened(offset)
        if problem:
            return problem
        self._note("palette interleave: opened via browser_command")
        self._post_stream_body(frame, self.rng.choice(["swipe", "vertical"]))
        if self.rng.random() < 0.5:
            problem = self._op_drag(frame)
        if not write_batch(["key escape"]):
            return problem or "harness stopped consuming while closing palette"
        time.sleep(0.2)
        return problem or self._zones_recovery("after palette interleave")

    # -- oracles ------------------------------------------------------------

    def _zones_recovery(self, context):
        """Every stream must leave the drag zones recoverable: within 2.5s the
        newest gate/push line must read open (or never have flipped off a true
        state). A stuck-closed gate is the drag-after-swipe regression
        class."""
        deadline = time.time() + 2.5
        last = None
        while time.time() < deadline:
            last = last_drag_gate()
            if last is None:
                self._warn_no_log()
                return None
            if last[0]:
                return None
            time.sleep(0.1)
        return (f"drag zones stuck closed {context} "
                f"(last log line: {last[1].strip()}; log tail:\n    "
                + "\n    ".join(log_tail(20)))

    def _palette_opened(self, offset):
        """The open must close the drag-zones gate on the palette's term
        within 1.5s; the gate was open before it (checked by the caller)."""
        if last_drag_gate() is None:
            self._warn_no_log()
            return None
        deadline = time.time() + 1.5
        while time.time() < deadline:
            if palette_gate_closed(log_since(offset)):
                return None
            time.sleep(0.1)
        return ("palette did not open: no 'drag zones gate -> false' line "
                "with palette=true after the open; log tail:\n    "
                + "\n    ".join(log_tail(20)))

    def _palette_stayed_closed(self, offset):
        """On Landing the open must leave the palette closed for 1.5s."""
        if last_drag_gate() is None:
            self._warn_no_log()
            return None
        deadline = time.time() + 1.5
        while time.time() < deadline:
            if palette_gate_closed(log_since(offset)):
                return ("palette opened over Landing: Cmd+T there focuses "
                        "the inline input; log tail:\n    "
                        + "\n    ".join(log_tail(20)))
            time.sleep(0.1)
        self._note("palette interleave: Landing kept the palette closed")
        return None

    def _warn_no_log(self):
        if not self.log_warned:
            self.log_warned = True
            print("  warning: no 'drag zones' lines in /tmp/chromium.log — "
                  "launch with RUST_LOG=debug for the drag/zones oracles; "
                  "gate checks are disabled this run")

    # -- posting ------------------------------------------------------------

    def _pick_point(self, frame, sidebar):
        x0, y0, w, h = frame
        if sidebar:
            x = x0 + w * self.rng.uniform(0.05, 0.30)
        else:
            x = x0 + w * self.rng.uniform(0.40, 0.90)
        return x, y0 + h * self.rng.uniform(0.20, 0.85)

    def _post_scroll(self, x, y, dx, dy, phase, momentum):
        Q = self.Q
        e = Q.CGEventCreateScrollWheelEvent(
            None, Q.kCGScrollEventUnitPixel, 2, int(dy), int(dx))
        Q.CGEventSetIntegerValueField(e, Q.kCGScrollWheelEventIsContinuous, 1)
        Q.CGEventSetIntegerValueField(
            e, Q.kCGScrollWheelEventScrollPhase, phase)
        Q.CGEventSetIntegerValueField(
            e, Q.kCGScrollWheelEventMomentumPhase, momentum)
        Q.CGEventSetLocation(e, Q.CGPointMake(x, y))
        Q.CGEventPost(Q.kCGHIDEventTap, e)
        self._note(f"  scroll ({x:.0f},{y:.0f}) dx={dx} dy={dy} "
                   f"phase={phase} momentum={momentum}")
        time.sleep(self.rng.uniform(0.005, 0.020))

    def _post_mouse(self, kind, x, y):
        Q = self.Q
        e = Q.CGEventCreateMouseEvent(
            None, kind, Q.CGPointMake(x, y), Q.kCGMouseButtonLeft)
        Q.CGEventPost(Q.kCGHIDEventTap, e)
        if kind != Q.kCGEventMouseMoved:
            self._note(f"  mouse kind={kind} ({x:.0f},{y:.0f})")
        time.sleep(self.rng.uniform(0.005, 0.020))

    def _note(self, line):
        self.glog.append(line)
        del self.glog[:-200]


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--seed", type=int,
                        default=random.randrange(1 << 32))
    parser.add_argument("--minutes", type=float, default=5.0)
    parser.add_argument("--gestures", action="store_true",
                        help="Tier C: post real CGEvents (phase-encoded "
                             "scroll streams, titlebar drags, overlay "
                             "interleaves); needs pyobjc-framework-Quartz "
                             "and Accessibility permission")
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
    gestures = None
    if args.gestures:
        Q = import_quartz()
        if tangent_window_frame(Q) is None:
            sys.exit("--gestures: no on-screen Tangent window found "
                     "(minimized? other display asleep?)")
        gestures = GestureFuzzer(Q, rng)
    history = []
    deadline = time.time() + args.minutes * 60
    batches = 0

    print(f"fuzz seed={args.seed} minutes={args.minutes} pid={pid} "
          f"baseline_visible={fuzzer.baseline_visible}"
          + (" gestures=on" if gestures else ""))

    def fail(reason):
        print(f"\nFAIL: {reason}")
        print(f"seed: {args.seed}  batches: {batches}")
        print("last batches:")
        for b in history[-10:]:
            for line in b:
                print(f"  {line}")
        if gestures and gestures.glog:
            print("last gesture ops:")
            for line in gestures.glog[-30:]:
                print(f"  {line}")
        sys.exit(1)

    while time.time() < deadline:
        batch = fuzzer.batch(state)
        if not batch:
            continue
        # Exercise the production checker as an explicit fuzzer operation;
        # the immediately following dump carries the authoritative verdict.
        batch.append("invariants")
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

        # Tier C: weave one real-input gesture op between harness batches.
        if gestures and rng.random() < 0.5:
            frame = tangent_window_frame(gestures.Q)
            if frame is None:
                fail("Tangent window not found on screen for gesture op")
            problem = gestures.round(frame)
            if problem:
                fail(problem)
            new_crashes = set(glob.glob(CRASH_GLOB)) - baseline_crashes
            if new_crashes:
                fail("new crash report(s) after gesture: "
                     f"{sorted(new_crashes)}")
            if chromium_pid() is None:
                fail("process died during gesture op")

        if batches % 25 == 0:
            print(f"  {batches} batches, "
                  f"{sum(len(s['tabs']) for s in state['spaces'])} tabs, "
                  f"{len(state['spaces'])} spaces, "
                  f"visible={state['visible_browser_count']}")

    gesture_summary = ""
    if gestures:
        gesture_summary = "  gestures: " + (", ".join(
            f"{name}={count}"
            for name, count in sorted(gestures.counts.items())) or "none")
    semantic_summary = ", ".join(
        f"{name}={count}"
        for name, count in sorted(fuzzer.semantic_counts.items())
    )
    print(f"\nPASS: {batches} batches, seed {args.seed}, no crashes, "
          f"invariants held. semantic ops: {semantic_summary}."
          f"{gesture_summary}")


if __name__ == "__main__":
    main()
