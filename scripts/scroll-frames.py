"""Measure a dev scroll-run using actual Metal presentation times.

Start run-tangent.sh with TANGENT_TRACE_PRESENT=1 and --tangent-test-input
pointing at a private test directory. In a long sidebar at its top, send
"scroll-run 120 390" through that directory's tangent-test-input.txt. This
script reads the log only. Run once per test window, after scrolling stops.
"""
import argparse
from collections import defaultdict
from pathlib import Path
import re
from statistics import median


PRESENT = re.compile(
    r"Tangent present layer=(\w+) frame=(\d+) cpu_us=(\d+) acquire_us=(\d+) "
    r"gpu_us=(\d+) sent=([0-9.]+) shown=\[([0-9.(), ]*)\]"
)
SCROLL = re.compile(r"Tangent sidebar offset=([0-9.]+) max=([0-9.]+)")


def moving_frames(lines, *, submissions=False):
    # Receipts can arrive several frames later and out of order. A zero
    # timestamp means the drawable was dropped before it reached the screen.
    receipts = {}
    rows = defaultdict(list)
    frame = None
    for line in lines:
        if match := PRESENT.search(line):
            layer, number, cpu, acquire, gpu, sent, shown = match.groups()
            frame = (layer, int(number), float(sent), int(cpu), int(acquire), int(gpu))
            for index, when in re.findall(r"\((\d+), ([0-9.]+)\)", shown):
                receipts[layer, int(index)] = float(when)
        elif frame and (match := SCROLL.search(line)):
            rows[frame[0]].append((*frame, float(match[1])))
            frame = None

    # Ignore stationary frames, including idle time and hover animations.
    for layer, frames in rows.items():
        changed = [f for prev, f in zip(frames, frames[1:]) if f[-1] != prev[-1]]
        if len(changed) < 2:
            continue
        times = [receipts.get((layer, f[1])) for f in changed]
        shown = [f[2] for f in changed] if submissions else sorted(t for t in times if t)
        if len(shown) < 2 or shown[-1] == shown[0]:
            continue
        delays = [(t - f[2]) * 1000 for f, t in zip(changed, times) if t]
        yield {
            "layer": layer,
            "span_s": shown[-1] - shown[0],
            "fps": (len(shown) - 1) / (shown[-1] - shown[0]),
            "frames": len(shown),
            "dropped": times.count(0),
            "pending": times.count(None),
            "travel_pt": max(f[-1] for f in frames) - min(f[-1] for f in frames),
            "gap_ms": [1000 * (b - a) for a, b in zip(shown, shown[1:])],
            "cpu_ms": [f[3] / 1000 for f in changed],
            "acquire_ms": [f[4] / 1000 for f in changed],
            "submit_to_display_ms": delays,
        }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("log", type=Path, nargs="?", default=Path("/tmp/chromium.log"))
    parser.add_argument("--submissions", action="store_true",
                        help="Measure CPU submission cadence on a virtual display without presentation timestamps")
    args = parser.parse_args()
    with args.log.open(errors="replace") as log:
        runs = list(moving_frames(log, submissions=args.submissions))
    if not runs:
        parser.error("No moving sidebar frames with valid timing samples")
    for run in runs:
        metric = "submissions/s" if args.submissions else "displayed FPS"
        print(f"{run['layer']}  {run['fps']:.1f} {metric} over {run['span_s']:.2f}s  "
              f"{run['frames']} frames  {run['travel_pt']:.0f} pt range")
        metrics = ["gap_ms", "cpu_ms", "acquire_ms"]
        if not args.submissions:
            print(f"  {run['dropped']} dropped  {run['pending']} unconfirmed")
            metrics.append("submit_to_display_ms")
        for name in metrics:
            values = sorted(run[name])
            print(f"  {name:<22} p50 {median(values):6.3f}  p95 {values[int(.95 * len(values))]:6.3f}  max {values[-1]:6.3f}")


if __name__ == "__main__":
    main()
