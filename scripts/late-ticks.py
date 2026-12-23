#!/usr/bin/env python3
"""Say why frames of the clock came late, from a TangentFrameRateTest log.

Usage: scripts/late-ticks.py [--hz 120] [--each] LOG [ACTION...]

Follows each frame that came more than half an interval late back to the
vsync it should have answered:
  link     the display link itself sent no vsync for that time
  soon     a vsync was passed over, because the frame before it had started
           late and was less than half an interval old
  old      a vsync was dropped as stale when it was finally taken
  frame    the frame before took the time, with its Core Animation commit
  thread   the vsync was sent in time and waited for the UI thread. Then
           follows what the thread did meanwhile: tasks by the place that
           posted them, "outside" for work in no task (AppKit, Core Animation,
           event handlers), and "sleep".
"""
import argparse
from collections import Counter, defaultdict
from pathlib import Path
import re

SPAN = re.compile(r"FrameSpan (begin|end)=(\S+)")
VSYNC = re.compile(r"FrameVSync clock=(\S+) t=([\d.]+) fired=([\d.]+) became=(\w+) us=(\d+)")
TICK = re.compile(r"TangentFrame win=\w+ t=([\d.]+) work=(\d+) next=(\d)")
BUSY = re.compile(r"FrameBusy t=([\d.]+) us=(\d+) what=(\S+)")


def overlap(start, end, a, b):
    return max(0.0, min(end, b) - max(start, a))


def held(busy, start, end):
    """What the thread did between two times, in ms, most first."""
    did = Counter()
    for at, spent, what in busy:
        part = overlap(at, at + spent, start, end)
        if part:
            did[what.split("/")[-1]] += part * 1000
    did["outside"] = max(0.0, (end - start) * 1000 - sum(did.values()))
    return did


def why(a, b, passed, interval):
    """The cause of the gap between frames `a` and `b`, and where to look."""
    if a["spent"] > interval:
        return "frame", (a["t"], a["t"] + a["spent"])
    for v in passed:
        if v["became"] == "soon":
            return "soon", (a["fired"], a["t"])
        if v["became"] == "old":
            return "old", (v["fired"], v["t"])
    if b["t"] - b["fired"] > interval / 3:
        return "thread", (b["fired"], b["t"])
    return "link", None


def close(name, vsyncs, ticks, busy, interval, rows, each):
    row = rows[name]
    for clock in {v["clock"] for v in vsyncs}:
        mine = [v for v in vsyncs if v["clock"] == clock]
        frames = [i for i, v in enumerate(mine) if v["became"] == "frame"]
        row["delay"] += [(mine[i]["t"] - mine[i]["fired"]) * 1000 for i in frames]
        for i, j in zip(frames, frames[1:]):
            a, b = mine[i], mine[j]
            # The frame's own line says whether it asked for another.
            asked = [n for t, n in ticks if a["t"] - 1e-4 <= t <= a["t"] + a["spent"]]
            if not (asked and asked[-1]):
                continue
            missed = max(1, round((b["t"] - a["t"]) / interval)) - 1
            row["due"] += missed + 1
            if not missed:
                continue
            cause, where = why(a, b, mine[i + 1:j], interval)
            row["cause"][cause] += missed
            did = held(busy, *where) if where else Counter()
            row["did"][cause].update(did)
            if each:
                top = ", ".join(f"{k} {v:.1f}" for k, v in did.most_common(4) if v > .1)
                print(f"{name} t={b['t']:.4f} gap {1000 * (b['t'] - a['t']):.1f} ms, "
                      f"delivered {1000 * (b['t'] - b['fired']):.1f} ms late: {cause} [{top}]")


def read(path, interval, wanted, each):
    rows = defaultdict(lambda: {"due": 0, "cause": Counter(), "did": defaultdict(Counter), "delay": []})
    name, live, vsyncs, ticks, busy = None, False, [], [], []

    def done():
        if name and (not wanted or name in wanted):
            close(name, vsyncs, ticks, busy, interval, rows, each)

    for line in Path(path).read_text(errors="replace").splitlines():
        if m := SPAN.search(line):
            if m[1] == "begin":
                done()
                name, live, vsyncs, ticks, busy = m[2], True, [], [], []
            else:
                live = False
        elif m := BUSY.search(line):
            busy.append((float(m[1]), int(m[2]) / 1e6, m[3]))
        elif live and (m := VSYNC.search(line)):
            vsyncs.append({"clock": m[1], "t": float(m[2]), "fired": float(m[3]), "became": m[4],
                           "spent": int(m[5]) / 1e6})
        elif live and (m := TICK.search(line)):
            ticks.append((float(m[1]), m[3] == "1"))
    done()
    return rows


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("log")
    parser.add_argument("action", nargs="*")
    parser.add_argument("--hz", type=float, default=120)
    parser.add_argument("--each", action="store_true", help="one line per late frame")
    args = parser.parse_args()
    rows = read(args.log, 1 / args.hz, set(args.action), args.each)
    print("| action | due | missed | causes | taken after ms p50 / p99 | what the thread did meanwhile, ms in all |")
    print("|" + "---|" * 6)
    for name, row in sorted(rows.items(), key=lambda r: -sum(r[1]["cause"].values())):
        delay = sorted(row["delay"]) or [0]
        did = Counter()
        for part in row["did"].values():
            did.update(part)
        print(f"| {name} | {row['due']} | {sum(row['cause'].values())} | "
              f"{', '.join(f'{k} {v}' for k, v in row['cause'].most_common()) or '-'} | "
              f"{delay[len(delay) // 2]:.1f} / {delay[int(len(delay) * .99)]:.1f} | "
              f"{', '.join(f'{k} {v:.0f}' for k, v in did.most_common(5) if v >= 1) or '-'} |")


if __name__ == "__main__":
    main()
